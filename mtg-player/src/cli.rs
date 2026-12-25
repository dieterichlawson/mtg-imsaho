use std::collections::HashMap;
use std::io::{self, Write, stdout};

use crossterm::{
    cursor, execute,
    event::{self, Event, KeyCode, KeyEvent, KeyModifiers},
    style::{Color, SetForegroundColor, SetBackgroundColor, SetAttribute, Attribute, ResetColor, Print},
    terminal::{self, Clear, ClearType},
};

use mtg_engine::actions::{Action, CombatPrompt, Target};
use mtg_engine::types::Step;
use mtg_engine::ids::{ObjectId, PlayerId};
use mtg_engine::types::CardType;
use mtg_engine::view::{GameView, PermanentView};

use crate::Player;

/// A writer that ends every line it forwards with CRLF, whatever the
/// terminal is doing.
///
/// The full-screen viewers paint by printing a row and letting the newline
/// both end it and return the cursor to column 0. That second half is not
/// the newline's: it is the tty's `OPOST`/`ONLCR` expanding LF into CRLF,
/// and nothing in this program guarantees that flag is on. Handed a
/// terminal that is already raw, crossterm's `disable_raw_mode` restores
/// the termios it snapshotted at its first `enable_raw_mode` — which is the
/// raw one — so cooked output never comes back and every viewer row started
/// at the column the last one ended, walking the page diagonally off the
/// screen (#470).
///
/// Writing CRLF at the source is correct on both terminals, since `ONLCR`
/// leaves an existing `\r` alone. This translates it so a painter can keep
/// writing `\n`: the guarantee then belongs to the painting rather than to
/// every one of its several dozen `Print` sites, which is how six screens
/// came to disagree with the three in the same file that get it right
/// (`render_paged`, `draw_ordering_screen`, `draw_set_screen` position with
/// `MoveTo`; `library_search_ui` and the two line readers write `\r\n`).
struct CrlfWriter<W: Write> {
    inner: W,
    /// Whether the last byte forwarded was a `\r`, so a `\n` opening the
    /// next write is not given a second one.
    after_cr: bool,
}

impl<W: Write> CrlfWriter<W> {
    fn new(inner: W) -> Self {
        Self { inner, after_cr: false }
    }
}

impl<W: Write> Write for CrlfWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut start = 0;
        for (i, &b) in buf.iter().enumerate() {
            if b != b'\n' {
                continue;
            }
            let already_cr = if i == 0 { self.after_cr } else { buf[i - 1] == b'\r' };
            self.inner.write_all(&buf[start..i])?;
            if !already_cr {
                self.inner.write_all(b"\r")?;
            }
            self.inner.write_all(b"\n")?;
            start = i + 1;
        }
        self.inner.write_all(&buf[start..])?;
        if let Some(&last) = buf.last() {
            self.after_cr = last == b'\r';
        }
        // The caller's bytes were all consumed, however many went out.
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Global flag: set to true when the user requests a hot reload (rr).
pub static HOT_RELOAD_REQUESTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// The (seat, prompt-kind) of the last decision that actually read input,
/// shared across both hotseat CliPlayer instances — the terminal's event
/// queue is process-global, so seat-crossing has to be tracked globally too.
static LAST_DECISION_IDENTITY: std::sync::Mutex<Option<(PlayerId, String)>> =
    std::sync::Mutex::new(None);

/// Drop whatever is already in the terminal's event queue.
///
/// The surviving bytes live in crossterm's parsed event queue, not the
/// kernel tty buffer, so this reads events, and raw mode must be on for
/// `poll` to see them.
///
/// Ctrl-C among them still quits: it answers no prompt, and a moment sooner,
/// before raw mode, it would have been the signal that quits. It was dropped
/// with the rest when it came while a prompt was being painted.
fn drain_type_ahead() {
    let was_raw = terminal::is_raw_mode_enabled().unwrap_or(false);
    tui_raw_on();
    while event::poll(std::time::Duration::ZERO).unwrap_or(false) {
        if let Ok(Event::Key(KeyEvent { code: KeyCode::Char('c'), modifiers, .. })) = event::read() {
            if modifiers.contains(KeyModifiers::CONTROL) {
                quit_at_prompt();
            }
        }
    }
    if !was_raw {
        tui_raw_off();
    }
}

/// `seat` is about to read input for a decision of kind `kind`. Pending
/// type-ahead is dropped when that identity differs from the last decision
/// that read — a different seat, or a different kind of prompt.
///
/// A keystroke must never answer a prompt the player has not been shown:
/// ordinary type-ahead against one seat's main-phase menu survived the seat
/// change and answered the other player's mandatory cleanup discard — and
/// picked which creature an opponent sacrificed to Tribute to Hunger
/// (issue #71).
///
/// **Every prompt that reads calls this before its first read**, and that is
/// the whole of the contract: the record is of the last decision that
/// actually read input, so a prompt that reads without calling leaves it a
/// lie about a decision that has already happened. Only the priority menu
/// called it, so the two combat prompts were invisible to it — and in a
/// hotseat game a combat prompt belongs to the OTHER seat, so the priority
/// menu after combat compared itself against the priority menu before it,
/// saw no change, and skipped the drain: `0:0` ⏎ `4` ⏎ typed in one burst
/// at p1's declare-blockers prompt spent the `4` on p0's main-phase menu
/// and opened p0's concede dialog (issue #360). The specialised prompts
/// reached by an early return out of `choose_action` — X funding, the
/// marking screens, the ordering screens, the pile split, the library
/// search — had the same hole.
///
/// Repeats of the SAME identity keep their type-ahead: spamming Enter
/// through your own priority prompts still works.
///
/// Keyed on the seat rather than on its name: every prompt has the view and
/// only some have the `CliPlayer`, and two seats may be given one name.
fn begin_decision(seat: PlayerId, kind: &str) {
    let id = (seat, kind.to_string());
    let mut last = match LAST_DECISION_IDENTITY.lock() {
        Ok(g) => g,
        Err(e) => e.into_inner(),
    };
    if last.as_ref() == Some(&id) {
        return;
    }
    *last = Some(id);
    drain_type_ahead();
}

/// The terminal settings from before the TUI ever touched them, captured
/// when the signal handlers are installed, for the handler to restore.
static SANE_TERMIOS: std::sync::OnceLock<libc::termios> = std::sync::OnceLock::new();

/// Signal handler: put the terminal back, then die with the conventional
/// 128+sig code. Restricted to async-signal-safe calls — `tcsetattr` with
/// a pre-captured termios, a `write(2)` of the bracketed-paste-off /
/// show-cursor sequences, `_exit` — so no crossterm, no locks, no
/// allocation (`OnceLock::get` after initialization is a plain atomic
/// load).
extern "C" fn restore_terminal_and_exit(sig: libc::c_int) {
    // An LLM seat's `claude -p` calls go down with us whichever handler
    // runs: the runner installs this one after a cc seat has installed its
    // own, and this used to replace it, so Ctrl-C, SIGTERM or a closed
    // window with a cli seat in the game left the calls' process trees
    // running under init (#686).
    crate::llm::claude_code_kill_live_calls_from_signal();
    restore_terminal_from_signal();
    unsafe { libc::_exit(128 + sig) };
}

/// Put the terminal back the way a shell needs it, and take the hot-reload
/// snapshot with us — from inside a signal handler, so only
/// async-signal-safe calls. A no-op for the terminal when no cli seat saved
/// one. Called by both fatal-signal handlers, so whichever was installed
/// last does all of it (#686, #687).
pub(crate) fn restore_terminal_from_signal() {
    unsafe {
        if let Some(t) = SANE_TERMIOS.get() {
            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, t);
            // Bracketed paste off, cursor back on, clear the screen, home
            // the cursor — one write of literal escape bytes, because a
            // signal handler may only call async-signal-safe functions and
            // `write` is the one that qualifies. Without the clear, a signal
            // death left the TUI frame on screen for the shell to paint into
            // (#235), the same defect the Ctrl-C key path had.
            let seq = b"\x1b[?2004l\x1b[?25h\x1b[2J\x1b[H";
            libc::write(libc::STDOUT_FILENO, seq.as_ptr().cast(), seq.len());
        }
        unlink_scratch_file();
    }
}

/// A scratch file this process must take with it when it dies.
///
/// The runner writes a hot-reload snapshot of the whole game state before
/// every decision, whether or not `--save` was given, and used to unlink it
/// only on the normal-completion path — so Ctrl-C, a signal, or a closed
/// window stranded a ~100 KB file holding both players' hands and libraries
/// in a world-readable /tmp, forever (issues #234, #239).
static SCRATCH_FILE: std::sync::OnceLock<std::ffi::CString> = std::sync::OnceLock::new();

/// Name the file to remove on the way out. Called once, before the game
/// starts; a second call is ignored.
pub fn unlink_on_exit(path: &str) {
    if let Ok(c) = std::ffi::CString::new(path) {
        let _ = SCRATCH_FILE.set(c);
    }
}

/// Remove the registered scratch file.
///
/// Async-signal-safe, so the signal handler above can call it: `unlink(2)`
/// is on the list, and `OnceLock::get` after initialization is a plain
/// atomic load.
pub fn unlink_scratch_file() {
    if let Some(path) = SCRATCH_FILE.get() {
        unsafe { libc::unlink(path.as_ptr()) };
    }
}

/// Ctrl-C at a prompt: put the terminal back, take the scratch file with
/// us, and exit as an interrupted program does.
///
/// "As an interrupted program does" is `128 + SIGINT`, which is what
/// `restore_terminal_and_exit` above already exits with when the same
/// keystroke arrives as a real signal. At a TUI prompt the terminal is in
/// raw mode, so Ctrl-C is delivered as a key event and never becomes
/// SIGINT — and this path exited 0, the status a game that reached game
/// over exits with. So the one keystroke had two answers, and
/// `mtg-runner --p1 cli … ; echo $?` printed 0 whether the game finished
/// or the operator abandoned it at turn 2: a wrapper script, a cron entry
/// or the playtest crew's tmux driver could not tell them apart (#574).
fn quit_at_prompt() -> ! {
    // Clear the frame on the way out, the same as the game-over path does
    // (#47). Restoring the terminal MODES without clearing left the whole
    // TUI on screen, and the shell prompt and every command after it painted
    // inside the abandoned game board (#235). This runs in normal context —
    // it is a key handler, not a signal handler — so it can do the full
    // reset rather than the async-signal-safe subset.
    reset_terminal_for_exit();
    unlink_scratch_file();
    std::process::exit(INTERRUPTED_EXIT_CODE);
}

/// What an interrupted run exits with: the shell's convention of
/// `128 + SIGINT`, and the same status the signal handler uses when Ctrl-C
/// arrives as a signal rather than as a key.
pub const INTERRUPTED_EXIT_CODE: i32 = 128 + libc::SIGINT;

/// True while a TUI prompt holds the terminal in raw mode, and the raw
/// termios itself — what the SIGCONT handler re-arms after a job-control
/// stop/resume put the tty back into cooked mode behind the app's back
/// (issue #104).
static RAW_MODE_ACTIVE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static RAW_TERMIOS: std::sync::OnceLock<libc::termios> = std::sync::OnceLock::new();

/// Enter raw mode for a prompt, capturing the raw termios once and
/// flagging the state for the SIGCONT handler (issue #104).
fn tui_raw_on() {
    let _ = terminal::enable_raw_mode();
    if RAW_TERMIOS.get().is_none() {
        unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(libc::STDIN_FILENO, &mut t) == 0 {
                let _ = RAW_TERMIOS.set(t);
            }
        }
    }
    RAW_MODE_ACTIVE.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Leave raw mode, clearing the SIGCONT re-arm flag first so a signal
/// racing the switch can't re-raw a terminal we just released.
fn tui_raw_off() {
    RAW_MODE_ACTIVE.store(false, std::sync::atomic::Ordering::SeqCst);
    let _ = terminal::disable_raw_mode();
}

/// SIGCONT handler: when the process was stopped (SIGTSTP/SIGSTOP) inside
/// a raw-mode prompt and resumed under a job-control shell, the shell
/// restores its own cooked termios across the stop. crossterm still
/// believes raw mode is on, so the cooked line discipline's `\n` never
/// parses as Enter and every prompt is permanently deaf (issue #104).
/// Re-arm the raw termios on resume. Async-signal-safe: an atomic load,
/// an initialized `OnceLock::get`, and `tcsetattr`.
extern "C" fn rearm_raw_mode_on_cont(_sig: libc::c_int) {
    if RAW_MODE_ACTIVE.load(std::sync::atomic::Ordering::SeqCst) {
        if let Some(t) = RAW_TERMIOS.get() {
            unsafe {
                libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, t);
            }
        }
    }
}

/// Whether a CLI seat has any usable terminal: stdin is a tty, or a
/// controlling terminal exists to fall back to (crossterm reads
/// `/dev/tty` when stdin is redirected). With neither, every
/// `event::read` fails instantly and the prompt loop is a silent
/// 100%-CPU spin (issue #103) — the runner uses this to refuse the
/// seat up front instead.
#[must_use]
pub fn terminal_available() -> bool {
    use std::io::IsTerminal;
    std::io::stdin().is_terminal() || std::fs::File::open("/dev/tty").is_ok()
}

thread_local! {
    static READ_ERRORS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// `event::read` with the issue-#103 guard. A read error used to mean
/// "retry immediately", which with no terminal at all turned every prompt
/// into a silent hot loop. Failures now back off, and an unbroken run of
/// them long enough to rule out a transient (EINTR from a signal, a
/// momentary EIO) restores the terminal and exits with an explanation.
fn read_event_guarded() -> Option<Event> {
    match event::read() {
        Ok(ev) => {
            READ_ERRORS.with(|c| c.set(0));
            Some(ev)
        }
        Err(_) => {
            let n = READ_ERRORS.with(|c| {
                let n = c.get().saturating_add(1);
                c.set(n);
                n
            });
            if n >= 200 {
                reset_terminal_for_exit();
                crate::stderr_line!("Error: cannot read terminal input (terminal gone?); exiting");
                std::process::exit(1);
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
            None
        }
    }
}

/// Install SIGHUP/SIGTERM/SIGINT/SIGQUIT handlers that restore the terminal
/// before exiting (issue #78), plus the SIGCONT re-arm handler for
/// stop/resume under a job-control shell (issue #104). A signal landing
/// while a prompt held the terminal in raw mode used to leave the pty raw
/// for the inheriting shell — no echo, no line editing, no Ctrl-C,
/// staircased output — on the ordinary close-the-window (SIGHUP) and
/// `kill`/`timeout` (SIGTERM) paths, forcing a blind `stty sane`. The
/// runner calls this once, before the first prompt, when a human CLI seat
/// exists.
pub fn install_terminal_restore_signal_handlers() {
    unsafe {
        let mut t: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(libc::STDIN_FILENO, &mut t) == 0 {
            let _ = SANE_TERMIOS.set(t);
        }
        let handler = restore_terminal_and_exit as extern "C" fn(libc::c_int);
        // SIGQUIT too, as the `claude -p` handler has had since #653: an
        // external `kill -QUIT` left the frame on screen, the tty in
        // -icanon -echo, and the hot-reload snapshot in /tmp (#687).
        for sig in [libc::SIGHUP, libc::SIGTERM, libc::SIGINT, libc::SIGQUIT] {
            libc::signal(sig, handler as libc::sighandler_t);
        }
        let cont_handler = rearm_raw_mode_on_cont as extern "C" fn(libc::c_int);
        libc::signal(libc::SIGCONT, cont_handler as libc::sighandler_t);
    }
}

/// Restore the terminal for normal line-oriented output after the TUI:
/// leave raw mode, clear the last rendered frame, and home the cursor.
/// The runner calls this before printing the end-of-game summary so the
/// summary doesn't land on top of a stale frame and visually merge with
/// leftover rows (issue #47).
pub fn reset_terminal_for_exit() {
    stop_working();
    tui_raw_off();
    let mut out = stdout();
    // Defensive: bracketed paste must never survive into the user's shell.
    let _ = execute!(out, event::DisableBracketedPaste);
    clear_frame(&mut out);
    let _ = out.flush();
}

/// Handle for the background spinner thread. Drop to stop.
pub struct SpinnerHandle {
    running: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// The thinking spinner's flag while one runs, so that [`stop_working`] —
/// and with it every new frame and every stderr line — stops it too
/// (#782's review: a forfeit WARN printed under it).
static THINKING: std::sync::Mutex<Option<std::sync::Arc<std::sync::atomic::AtomicBool>>> =
    std::sync::Mutex::new(None);

/// The "working" indicator a person sees while the program does work they
/// are waiting on (issue #566): the engine resolving what they just did,
/// the other seat's turn, a `--resume` building its first frame.
///
/// It paints onto the frame already on screen — nothing is re-rendered —
/// and only after [`WORKING_DELAY`], so a decision that takes 40 ms shows
/// nothing and one that takes 16 s says the program is alive. A delay
/// rather than a board-size threshold: it needs no guess at how big is too
/// big, and stays right as the engine gets faster or slower. The next
/// frame stops it ([`stop_working`]) before it draws.
struct Working {
    running: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

static WORKING: std::sync::Mutex<Option<Working>> = std::sync::Mutex::new(None);

/// Held while the indicator paints, and by [`stop_working`], so a paint is
/// never half-done under the frame that replaces it.
static WORKING_PAINT: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// How long work goes unremarked before the indicator appears.
const WORKING_DELAY: std::time::Duration = std::time::Duration::from_millis(200);

/// Set to `1` to never show the indicator — the pty tests, which assert on
/// the raw byte stream, set it.
pub const NO_WORKING_INDICATOR_ENV: &str = "MTG_CLI_NO_WORKING_INDICATOR";

/// Overrides [`WORKING_DELAY`], in milliseconds; for testing the indicator.
pub const WORKING_DELAY_ENV: &str = "MTG_CLI_WORKING_DELAY_MS";

/// Start the indicator, unless one is already running or it is turned off.
pub fn start_working() {
    // `true` or `yes` left the indicator on in silence (#915): read as the
    // other on-or-off settings are, and said.
    if crate::llm::env_flag(NO_WORKING_INDICATOR_ENV) {
        return;
    }
    // Read before taking WORKING: the warning goes through `stderr_line!`,
    // which stops the indicator, which takes WORKING.
    let delay = match std::env::var(WORKING_DELAY_ENV) {
        Err(_) => WORKING_DELAY,
        Ok(v) if v.trim().is_empty() => WORKING_DELAY,
        Ok(v) => v.trim().parse::<u64>().map_or_else(|_| {
            crate::llm::unknown_setting(WORKING_DELAY_ENV, &v,
                &format!("the delay stays {} ms (a whole number of milliseconds sets one)", WORKING_DELAY.as_millis()));
            WORKING_DELAY
        }, std::time::Duration::from_millis),
    };
    let mut slot = match WORKING.lock() { Ok(g) => g, Err(e) => e.into_inner() };
    if slot.is_some() {
        return;
    }
    let running = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let flag = std::sync::Arc::clone(&running);
    std::thread::spawn(move || {
        use std::sync::atomic::Ordering::SeqCst;
        let began = std::time::Instant::now();
        while began.elapsed() < delay {
            if !flag.load(SeqCst) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let frames = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
        let mut i = 0;
        loop {
            {
                let _paint = match WORKING_PAINT.lock() { Ok(g) => g, Err(e) => e.into_inner() };
                if !flag.load(SeqCst) {
                    return;
                }
                // The top row's right end: the turn bar, which every frame
                // draws and nothing reads at the far right.
                let label = format!(" working {} ", frames[i % frames.len()]);
                let w = terminal::size().map_or(100, |(w, _)| w);
                let col = w.saturating_sub(u16::try_from(label.chars().count()).unwrap_or(0));
                let mut out = stdout();
                let _ = execute!(out, cursor::SavePosition, cursor::MoveTo(col, 0),
                    SetForegroundColor(Color::DarkYellow), Print(&label), ResetColor,
                    cursor::RestorePosition);
                let _ = out.flush();
            }
            i += 1;
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    });
    *slot = Some(Working { running });
}

/// Clear the whole terminal for a new frame, stopping the working
/// indicator first. Every full-screen painter goes through this: two that
/// cleared the screen themselves — the ordering screen and the card
/// browser — never stopped it, so "working ⠙" spun over the screen's own
/// title for as long as the program waited on the player (#782).
fn clear_frame(out: &mut impl Write) {
    stop_working();
    let _ = execute!(out, Clear(ClearType::All), cursor::MoveTo(0, 0));
}

/// Stop the indicator, if it is running, before anything draws over it.
pub fn stop_working() {
    let mut slot = match WORKING.lock() { Ok(g) => g, Err(e) => e.into_inner() };
    let thinking = match THINKING.lock() { Ok(mut g) => g.take(), Err(e) => e.into_inner().take() };
    if let Some(t) = &thinking {
        t.store(false, std::sync::atomic::Ordering::SeqCst);
    }
    if let Some(w) = slot.take() {
        w.running.store(false, std::sync::atomic::Ordering::SeqCst);
    }
    // Wait out a paint in progress: past this lock neither paints again.
    drop(match WORKING_PAINT.lock() { Ok(g) => g, Err(e) => e.into_inner() });
}

impl Drop for SpinnerHandle {
    fn drop(&mut self) {
        self.running.store(false, std::sync::atomic::Ordering::SeqCst);
        // Wait out a paint in progress, the handshake `stop_working` has:
        // left to die on its own, one more glyph could land over the next
        // frame (#782).
        drop(match WORKING_PAINT.lock() { Ok(g) => g, Err(e) => e.into_inner() });
    }
}

/// A player that interacts via a terminal UI.
/// What step/turn the player wants to auto-pass until.
#[derive(Clone, Debug)]
enum PassMode {
    /// Pass until our next Main Phase 1.
    UntilNextTurn {
        activated_turn: u32,
        /// True when 'f' was pressed on our own turn before our precombat
        /// main — our "next Main Phase 1" is then still THIS turn's, so the
        /// break clauses must not wait for a later turn number (issue #45).
        before_our_main: bool,
    },
}

/// Which trailing rows a target chooser offers below the targets.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ChooserRows {
    /// One target to pick, or abandon the cast.
    CancelOnly,
    /// One of an "up to N" batch: pick, stop here and cast, or abandon.
    DoneThenCancel,
}

/// The last row of a target chooser: the way out, named after what it
/// abandons. A cast and an activation are the two things a chooser is ever
/// opened for, and the hint line recognises a chooser by this row.
const CANCEL_CAST: &str = "Cancel the cast";
const CANCEL_ACTIVATION: &str = "Cancel the activation";

/// The most rows the X prompt's plan wraps to under its reader (#938).
const X_PLAN_ROWS: u16 = 4;

/// The plan rows the X prompt has under a reader on row `r`: up to
/// `X_PLAN_ROWS`, leaving the screen's rows for the notice under them.
fn x_plan_room(r: u16) -> u16 {
    terminal::size().map_or(X_PLAN_ROWS, |(_, h)| h.saturating_sub(r + 2)).min(X_PLAN_ROWS)
}

/// What a line typed at a target chooser means.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TargetInput {
    Pick(usize),
    Done,
    Cancel,
    Panel(char),
    /// The `m` the frame advertises whenever the menu is longer than the
    /// pane. It used to be answered with "Invalid input 'm'" on the same
    /// frame that offered it (issue #261).
    NextPage,
    /// `p`, the way back (issue #255).
    PrevPage,
    Invalid,
}


/// Why auto-pass stops at a prompt.
///
/// It used to be a bare `bool`, and the refusal message was reconstructed
/// afterwards by looking for the first actionable-looking thing on the menu —
/// so a prompt blocked by the postcombat-main stop was reported as having "a
/// castable spell it would skip" (issue #294). The reason travels with the
/// decision now, so what the player is told is what actually happened.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BreakReason {
    /// A land drop is once per turn and free, so it is never passed (#39).
    LandPlay,
    /// The Main Phase 1 auto-pass was passing towards.
    TargetMainPhase,
    /// A sorcery-speed action on your own turn.
    MeaningfulAction,
    /// Something on the stack you have a real answer to.
    StackResponse,
    /// The opponent is attacking.
    Attackers,
    /// An attacker of yours was blocked (#798).
    Blocked,
    /// Your own postcombat main, for removal on damaged creatures.
    YourPostcombatMain,
    /// The Main Phase 1 auto-pass was passing towards went by unseen (a
    /// pass-only one, which the engine or the menu passes): the first
    /// priority after it (#972).
    TargetMainPassed,
}

impl BreakReason {
    /// The clause, in the second half of "Auto-pass not engaged: this prompt
    /// has ...".
    fn describe(self) -> &'static str {
        match self {
            BreakReason::LandPlay =>
                "a land play it would skip. Pass with 0 first to decline it",
            BreakReason::TargetMainPhase =>
                "the Main Phase 1 auto-pass passes towards — there is nothing left to skip",
            BreakReason::MeaningfulAction =>
                "an action of yours it would skip. Pass with 0 first to decline it",
            BreakReason::StackResponse =>
                "something on the stack to respond to. Pass with 0 to decline",
            BreakReason::Attackers =>
                "an attack to respond to. Pass with 0 to decline",
            BreakReason::Blocked =>
                "a blocked attacker of yours to respond to. Pass with 0 to decline",
            BreakReason::YourPostcombatMain =>
                "your postcombat main phase, a stop auto-pass always honours. \
                 Pass with 0 to move on",
            BreakReason::TargetMainPassed =>
                "the Main Phase 1 auto-pass passes towards behind it — there is nothing left to skip",
        }
    }
}

/// One round of an "up to N targets" prompt (see `prompt_target_up_to`).
///
/// It serves both "up to N" slots — a bare `UpToTargets` spell and the wide
/// second slot of a `TwoTargets` spell, which used to have a chooser of its
/// own with no Cancel row (issue #288).
enum UpToPick {
    Pick(mtg_engine::actions::Target),
    Done,
    Cancel,
}

/// Display width of one character in terminal columns (CJK and other wide
/// characters take two cells). Clipping by `char` count let 20 wide chars
/// overflow a 40-column region and wrap over neighbouring panels (#109).
/// The printable form of typed or pasted text.
///
/// Control and escape bytes become a visible placeholder instead of being
/// written to the terminal, where they are *executed*: a pasted `ESC[1;1H`
/// moved the cursor home and painted over the frame, and the error notice
/// then replayed it on every re-render (issue #282). A paste of ordinary
/// terminal output — a log line with colour codes — contains them by
/// accident.
///
/// Public because the terminal is not the only place untrusted text is
/// printed: a save file's deck names reach the runner's banner, its
/// game-over summary and the `--log` (issue #315), and the same rule has to
/// hold there. One definition, so a second sink cannot be fixed differently.
pub fn sanitize_for_display(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { '\u{00b7}' } else { c }).collect()
}

/// The user's input, quoted for an error notice: sanitised so a pasted
/// escape sequence is not re-executed on every render (#282), and clipped so
/// one long entry cannot wrap over the whole frame and splice the prompt row
/// into itself (#283). The echo is capped, so the player never sees how long
/// the line is until they press Enter — the notice must not be the place
/// they find out.
fn quote_input(input: &str) -> String {
    const MAX: usize = 40;
    let shown = sanitize_for_display(input);
    if str_cols(&shown) <= MAX {
        return shown;
    }
    format!("{}\u{2026}", clip_cols(&shown, MAX))
}

/// The X values a board can pay, as one line a prompt can print.
///
/// Runs of consecutive values collapse to `a-b`, so the ordinary case (every
/// source makes one mana) reads `0-7` rather than eight numbers. A board of
/// two-mana rocks does not collapse, so the line is capped and ends with the
/// largest value: a list nobody can read is the failure mode `clip` exists
/// for, and the ceiling is the number a player most wants (#595, #318).
fn describe_fundable_x(values: &[u32]) -> String {
    const MAX_COLS: usize = 44;
    let mut runs: Vec<String> = Vec::new();
    let mut i = 0;
    while i < values.len() {
        let start = values[i];
        let mut end = start;
        while i + 1 < values.len() && values[i + 1] == end + 1 {
            i += 1;
            end = values[i];
        }
        runs.push(if start == end { format!("{start}") } else { format!("{start}-{end}") });
        i += 1;
    }
    let full = runs.join(", ");
    if str_cols(&full) <= MAX_COLS || runs.len() < 3 {
        return full;
    }
    // Keep a prefix and the last value, so both ends of the set are stated.
    let last = runs.last().expect("runs is non-empty").clone();
    let budget = MAX_COLS.saturating_sub(str_cols(&last) + 5);
    let mut kept: Vec<String> = Vec::new();
    let mut cols = 0;
    for run in &runs[..runs.len() - 1] {
        let next = cols + str_cols(run) + 2;
        if next > budget {
            break;
        }
        cols = next;
        kept.push(run.clone());
    }
    format!("{}, \u{2026} {last}", kept.join(", "))
}

thread_local! {
    /// Set while a reader is handling a typed `concede` itself, and until it
    /// hands the screen its next line: the screen's last refusal is about
    /// the input before, which the concede question replaced (#1019).
    static NOTICE_HELD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A screen's notice as its redraw paints it: none while a reader holds it
/// (#1019). "Invalid input 'zz'" was drawn above "Are you sure you want to
/// concede?", which read as though `concede` was the invalid input, and on
/// the X prompt it was drawn again after the "no" had been accepted.
fn unheld(notice: Option<&str>) -> Option<&str> {
    notice.filter(|_| !NOTICE_HELD.with(std::cell::Cell::get))
}

/// A typed index, read as `str::parse::<usize>` reads it, except that a run
/// of digits too long for a `usize` is `usize::MAX`: a number out of
/// range, which the prompt answers with its range, not a syntax error
/// (#1017). The mark, order and amount screens already said so; the attack
/// and block screens called "99999999999999999999" invalid input. A word
/// is still `None`.
fn read_index(tok: &str) -> Option<usize> {
    tok.parse::<usize>().ok()
        .or_else(|| (!tok.is_empty() && tok.bytes().all(|b| b.is_ascii_digit())).then_some(usize::MAX))
}

/// How a refusal names the number it is refusing: what was typed, and what
/// the parser made of it when the two differ.
///
/// `str::parse` normalizes before the range check — `+7`, `007` and `7` are
/// all 7 — so a message that echoes only the parsed value cannot tell a
/// player which of those they typed. On the bottoming screen `0 7`, `007`
/// and `0,7` produced one byte-identical sentence, none of which was the
/// line that had been typed, and #322 deliberately turns an unbound
/// keystroke between two digits into a space, so `0<Tab>7` and `07` are two
/// genuinely different inputs a player could not tell apart from the answer
/// (issue #562).
///
/// Ordinary input reads exactly as it did — `7` is `7` — so every message
/// keeps its shape and only the odd forms grow the gloss.
fn refused_number(typed: &str, parsed: usize) -> String {
    // A number too long to read, which `read_index` reads as usize::MAX,
    // is named as typed: "(read as 18446744073709551615)" is a number the
    // player never typed (#1017).
    if parsed == usize::MAX && typed != parsed.to_string() {
        return format!("'{}'", quote_input(typed));
    }
    if typed == parsed.to_string() {
        parsed.to_string()
    } else {
        format!("'{}' (read as {parsed})", quote_input(typed))
    }
}

/// Blank `cols` display columns at (`col`, `row`), leaving the cursor where
/// it started — the bounded form of `Clear(ClearType::UntilNewLine)`.
///
/// `UntilNewLine` erases from the cursor to the right edge of the TERMINAL.
/// Every prompt in this file is drawn inside the middle panel, so every
/// erase one of them does ran through the frame's own border and on across
/// the CARDS pane beside it, blanking whichever line of card text shared
/// the row — sometimes a card's name-and-cost line, so the entry below it
/// showed as a bare type line with no name, and sometimes an oracle line,
/// so Moonmist read as preventing ALL combat damage with its
/// Werewolf/Wolf exception invisible at the moment the player was deciding
/// (issue #355). It happened on every frame, at every prompt, before a key
/// was pressed.
///
/// #53, #109 and #320 bounded what the prompts PRINT to the panel edge;
/// this is the same collision on what they ERASE, and it is bounded the
/// same way. Nothing in this file may reach past the panel in either
/// direction, which `mtg-runner/tests/cli_pty.rs` holds it to.
fn clear_cols(out: &mut impl Write, col: u16, row: u16, cols: usize) {
    let _ = execute!(out, cursor::MoveTo(col, row), Print(" ".repeat(cols)),
        cursor::MoveTo(col, row));
}

/// A keyword as the CARDS pane and the `i` inspector head their `Keywords:`
/// line — the printed word (`Keyword::label`), sentence-cased.
///
/// The panes that print this line and the rows that print `(first strike,
/// vigilance)` inline used to each carry their own idea of the spelling:
/// two had a name table, two Debug-formatted the variant and lowercased it,
/// and one Debug-formatted it and did not. So the battlefield row said
/// "firststrike" while the CARDS pane one column over said "First strike",
/// for the same keyword on the same creature on the same screen (#363).
/// There is one table now, in the engine beside the enum; the only thing
/// left to differ about is the case.
fn keyword_title(k: mtg_engine::types::Keyword) -> String {
    let word = k.label();
    let mut c = word.chars();
    match c.next() {
        Some(first) => first.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// What of a typed line the echo shows in `cap` columns: all of it when it
/// fits, else its END behind a "…", as a shell scrolls. Keeping the start
/// hid the pair just typed, which is the one a person checks as they type
/// (#964).
fn echo_text(typed: &str, cap: usize) -> String {
    if str_cols(typed) <= cap {
        return typed.to_string();
    }
    if cap == 0 {
        return String::new();
    }
    let mut cols = 0;
    let mut tail: Vec<char> = Vec::new();
    for c in typed.chars().rev() {
        let w = col_width(c);
        if cols + w > cap - 1 {
            break;
        }
        cols += w;
        tail.push(c);
    }
    std::iter::once('\u{2026}').chain(tail.into_iter().rev()).collect()
}

/// Repaint an input line from the buffer in `cap` display columns, its end
/// kept when it does not fit (`echo_text`).
///
/// The readers used to keep a parallel model of what was on screen and paint
/// deltas into it. It desynchronised from the buffer three ways — a grapheme
/// cluster erased more cells than it owned, a zero-width mark erased none,
/// and a wide character that did not fit was skipped while a narrower one
/// after it was not — and once it did, the line rendered EMPTY while the
/// buffer still held a character, so Enter attacked with everything or cast
/// for max X (issue #281). Painting the whole line from the buffer cannot
/// drift from it.
fn repaint_input_line(out: &mut io::Stdout, col: u16, row: u16, buf: &str, cap: usize) {
    let shown = echo_text(&sanitize_for_display(buf), cap);
    // `cap` is what this row is allowed to print; it is therefore also what
    // it is allowed to erase (#355).
    clear_cols(out, col, row, cap);
    let _ = execute!(out, Print(shown));
    let _ = out.flush();
}

/// What one key does to the line being typed at a prompt. Shared by both
/// line readers, so the two cannot disagree about it.
///
/// Three kinds of key reach here (Enter, Ctrl-C and the readers' own
/// shortcuts are taken before it):
///
/// - a plain character is typed;
/// - Backspace and Ctrl-U edit (#79);
/// - everything else — Tab, the arrows, Home/End, Delete, the function
///   keys, and any Ctrl/Alt chord — is a SEPARATOR: it is never typed as a
///   character (#51: Ctrl-L must not become the `l` shortcut, and crossterm
///   reports Ctrl-\ as the digit `4` with CONTROL set), but it is not
///   dropped either. Dropping it silently concatenated the digits typed on
///   either side of it: `0 <Tab> 1` became the buffer `01`, which the reader
///   accepted as option 1 — at a mulligan-bottoming prompt, an irreversible
///   choice the player never typed (issue #322). As a separator the same
///   keystrokes read `0 1`, which every numeric prompt refuses out loud, and
///   which a multi-select prompt reads as the two indices they are.
///
/// Whether `ev` is the key `c` pressed alone: no Ctrl and no Alt (Shift is
/// part of the character, so `R` is not `r`). The key chords this reader
/// binds (`rr`) are made of plain keys; a Ctrl or Alt chord on the same
/// letter is unbound, and goes to [`edit_line`] as a separator (#1051).
fn is_plain_char(ev: &Event, c: char) -> bool {
    matches!(ev, Event::Key(KeyEvent { code: KeyCode::Char(k), modifiers, .. })
        if *k == c && !modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT))
}

/// Returns whether the buffer changed, so the caller knows to repaint.
fn edit_line(buf: &mut String, code: KeyCode, modifiers: KeyModifiers) -> bool {
    match code {
        KeyCode::Backspace => buf.pop().is_some(),
        KeyCode::Char('u') if modifiers.contains(KeyModifiers::CONTROL) => {
            let had = !buf.is_empty();
            buf.clear();
            had
        }
        KeyCode::Char(c) if !modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
            buf.push(c);
            true
        }
        _ => {
            // One separator is enough, and one at the start would only be
            // trimmed: the buffer is read with its ends trimmed, so a Tab
            // pressed before or after a number changes nothing.
            if buf.is_empty() || buf.ends_with(' ') {
                false
            } else {
                buf.push(' ');
                true
            }
        }
    }
}


fn col_width(c: char) -> usize {
    unicode_width::UnicodeWidthChar::width(c).unwrap_or(0)
}

/// Truncate `s` to at most `max` display COLUMNS (not chars).
fn clip_cols(s: &str, max: usize) -> String {
    let mut cols = 0;
    let mut out = String::new();
    for c in s.chars() {
        let w = col_width(c);
        if cols + w > max {
            break;
        }
        cols += w;
        out.push(c);
    }
    out
}

/// The rows the frame keeps above any prompt block, however short the
/// pane: the header, the battlefield rule, the opponent's status line, the
/// divider, your status line and the HAND rule (#960).
const FRAME_KEPT_ROWS: usize = 6;

/// The columns a prompt's label leaves for what is typed after it (#964),
/// counting the border column the echo's cap keeps clear: a block pair or
/// an X at a line prompt, "yes" at a yes/no question. Small, so a hint that
/// fitted beside a short answer ("X (0-5, c = cancel the activation, or
/// concede) = " at 100 columns) still fits whole.
const LINE_ECHO_ROOM: usize = 6;
const YN_ECHO_ROOM: usize = 4;

/// What a pager's marker says the keys are. One string per pager, so the
/// row can be measured before the page it describes is chosen.
const MENU_PAGE_KEYS: &str = "m/p = next/prev page (any number works)";
const ATTACKERS_PAGE_KEYS: &str = "m = next page";
const BLOCKERS_PAGE_KEYS: &str = "b = next page";

/// The footer a full-screen viewer shows when its list does not fit, and the
/// one the deck browser shows. Named so the pager can measure the chrome it
/// will draw before it chooses the page that fits under it (#365).
const VIEWER_PAGED_FOOTER: &str = "  n=next page, p=previous, enter=return: ";
/// The footer of the inspector's detail page when it fits whole.
const DETAIL_FOOTER: &str = "  Press enter to return to list...";
const DECK_PAGED_FOOTER: &str = "  Enter number for details, n=next page, p=previous, enter=return: ";

/// The side viewers every prompt's reader steps into, in the order a hint
/// line lists them: the key, and what the hint calls it.
///
/// The hint line under a prompt is the only documentation these have, so
/// what it lists and what the reader accepts have to be the same set. They
/// were not: `menu_hints` was written before the inspector existed and
/// never learned `i`, so the viewer that answers "what is actually on the
/// battlefield, with counters and damage and combat role" was accepted and
/// advertised nowhere at the priority menu, the mulligan prompt, the
/// bottoming prompt, the cleanup discard, the trigger ordering and every
/// target chooser — while the three combat prompts, which kept their own
/// copies of the string, did advertise it. A player who never fought a
/// combat never learned the key existed (issue #366).
///
/// One table, and `viewer_hints` renders it, so a viewer added to the
/// reader cannot be missing from the line; `panel_keys_are_all_advertised`
/// holds the two together.
const VIEWERS: &[(char, &str)] = &[
    ('d', "deck"),
    ('l', "log"),
    ('g', "gy"),
    ('e', "exile"),
    ('i', "inspect"),
    ('s', "stack"),
];

/// The pane keys a prompt's reader accepts, as a string to test membership
/// against.
fn panel_keys() -> String {
    VIEWERS.iter().map(|(k, _)| *k).collect()
}

/// The payload a confirmed `concede` unwinds with, out of whichever screen
/// was asking, to [`answer_or_concede`] (#676).
struct ConcedeRequested;

/// Whether a line typed at a prompt is the word that concedes the game: the
/// exact word, after trimming, in any case. One word for every screen, so
/// none of them has to reserve a key of its own, and nothing shorter, so a
/// screen's own answers cannot be mistaken for it.
fn is_concede_word(line: &str) -> bool {
    line.trim().eq_ignore_ascii_case("concede")
}

/// Run one screen; if the player conceded from inside it, the answer is
/// `Action::Concede` instead of whatever the screen would have returned.
///
/// The screens are a dozen separate read loops — the mulligan, the combat
/// declarations, every marker and every mid-resolution question — and a
/// person may concede at any of them (CR 104.3a). The word is recognised in
/// the two line readers all of them use, and a confirmed concede unwinds
/// back here rather than being threaded through each loop's return value.
fn answer_or_concede(f: impl FnOnce() -> Action) -> Action {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(action) => {
            // The answer is given and the person is now waiting on what it
            // sets off: the engine, and the other seat (#566).
            start_working();
            action
        }
        Err(payload) if payload.is::<ConcedeRequested>() => Action::Concede,
        Err(payload) => std::panic::resume_unwind(payload),
    }
}

/// `  [d=deck] [l=log] ... [s=stack] [m/p=page]` — the viewers, then the
/// pager key this prompt uses (`p` everywhere but the blockers prompt,
/// where `p` is already a pairing).
fn viewer_hints(page_key: char) -> String {
    let mut line = String::from("  ");
    for (k, what) in VIEWERS {
        line.push_str(&format!("[{k}={what}] "));
    }
    line.push_str(&format!("[m/{page_key}=page] [concede]"));
    line
}
/// One line of input at a card-set prompt.
#[derive(Debug)]
enum SetInput {
    Toggle(Vec<usize>),
    All,
    None,
    Confirm,
    Cancel,
    Pane(char),
    NextPage,
    PrevPage,
    Invalid(String),
}

/// How to answer a set-picking screen, and the panes it can step into.
const SET_HOW_TO: &str = " Type a number to mark or unmark it, several at once if you like. [a=all] [n=none] [enter = done] [s=stack] [i=board] [g=gy] [e=exile] [l=log] [d=deck] [m/p=page] [concede]";

/// What the screen says when the idle key would commit an empty answer
/// nobody chose (issue #262).
const SET_NOTHING_MARKED: &str =
    "nothing marked — mark the cards you want, or press n for none and then enter";

/// One "choose some of these" screen: what it is called, what it asks, the
/// rows to mark, how many may be marked, and whether it can be abandoned.
///
/// The rows are [`MenuLabel`]s, the same shape the numbered menus carry, so
/// this screen tells two rows that read alike apart the way every other
/// numbered prompt in the program does (#136, #257, #258). It took finished
/// strings and printed them, so the screen that replaced the enumerated
/// target menus asked "choose up to two target creatures" as seven
/// identical rows (#512). What has nothing to tell apart — two copies of a
/// card in hand really are interchangeable — carries no ids and reads
/// exactly as before.
struct SetPick {
    title: String,
    question: String,
    rows: Vec<MenuLabel>,
    min: usize,
    max: usize,
    /// `Some(label)` when `c` abandons the choice — an additional cost can
    /// be backed out of, a turn-based action cannot.
    cancel: Option<&'static str>,
}

/// How to answer an ordering screen, and the panes it can step into.
const ORDER_HOW_TO: &str = " Type the numbers in order, e.g. \"2 0 1\". [enter = keep the order shown] [s=stack] [i=board] [g=gy] [e=exile] [l=log] [d=deck] [m/p=page] [concede]";



/// One row of one side of the battlefield pane.
#[derive(Clone, Debug, PartialEq, Eq)]
enum BfRow {
    /// The lands summary, drawn entry by entry in its own colours, standing
    /// for this many lands.
    Lands(usize),
    /// Any other row: its colour, its text, and how many permanents it
    /// stands for (a collapsed "3x" row is three).
    Line(Option<Color>, String, usize),
}

/// The page of a menu `render_paged` drew: which rows, and what it had to
/// fit them in — enough for the caller to page backwards exactly when the
/// rows are of uneven height (issue #318).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct MenuPage {
    /// The first row shown.
    offset: usize,
    /// How many rows were shown from it.
    shown: usize,
    /// Lines the menu had available.
    avail: usize,
    /// Lines the paging marker takes in the pane it was drawn in.
    marker_h: usize,
    /// Every row's height in lines, wrapped to the pane it was drawn in.
    heights: Vec<usize>,
}

/// What the engine handed the ordering screen: a player's simultaneous
/// triggers, to be put on the stack (CR 603.3b, issue #325).
struct OrderingPrompt<'a> {
    description: &'a str,
    /// One line of text per option, as the engine names them.
    options: &'a [String],
    /// The parts of each trigger, parallel to `options`; empty for a
    /// prompt from an older save.
    details: &'a [mtg_engine::state::TriggerOrderOption],
}

/// One line of input at the combat damage division prompt, read.
#[derive(Clone, Debug, PartialEq, Eq)]
enum AmountInput {
    /// An amount in range.
    Amount(u32),
    /// One of the info panes.
    Pane(char),
    /// Refused, with the reason to show.
    Invalid(String),
}

/// One line of input at the ordering prompt, read.
#[derive(Clone, Debug, PartialEq, Eq)]
enum OrderInput {
    /// A complete ordering: every index exactly once.
    Order(Vec<usize>),
    /// One of the info panes.
    Pane(char),
    NextPage,
    PrevPage,
    /// Refused, with the reason to show.
    Invalid(String),
}

/// How a line of the ordering screen is painted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Style { Title, Bold, Dim, Row, Plain }

/// The slice of a screen's body lines on show, for paging a body taller
/// than the terminal with `m`/`p`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BodyPage {
    start: usize,
    end: usize,
    len: usize,
    avail: usize,
    paged: bool,
}

impl BodyPage {
    fn new(len: usize, avail: usize, offset: usize) -> Self {
        let paged = len > avail;
        // One line goes to the "… showing" marker when paging.
        let per_page = if paged { avail.saturating_sub(1).max(1) } else { avail };
        let start = if paged { offset.min(len.saturating_sub(1)) / per_page * per_page } else { 0 };
        let end = (start + per_page).min(len);
        BodyPage { start, end, len, avail, paged }
    }

    fn per_page(&self) -> usize {
        if self.paged { self.avail.saturating_sub(1).max(1) } else { self.avail.max(1) }
    }

    /// `m`: the next page, wrapping to the top.
    fn next_offset(&self) -> usize {
        if self.end >= self.len { 0 } else { self.end }
    }

    /// `p`: the previous page, wrapping to the last.
    fn prev_offset(&self) -> usize {
        if self.start == 0 {
            self.len.saturating_sub(1) / self.per_page() * self.per_page()
        } else {
            self.start.saturating_sub(self.per_page())
        }
    }
}

/// One combat-list row as it will be drawn: the entry's lines, and the

/// caller's coloured note — kept whole, on the last line or on lines of its
/// own (issues #328, #318).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct CombatRowLayout {
    /// The entry, wrapped to the pane.
    lines: Vec<String>,
    /// The note as the caller passed it (leading space included).
    note: String,
    /// The note wrapped onto lines of its own, when it did not fit after
    /// the entry's last line. Empty when it did, or when there is no note.
    note_lines: Vec<String>,
}

impl CombatRowLayout {
    /// Lines the row takes on screen.
    fn height(&self) -> usize {
        self.lines.len() + self.note_lines.len()
    }

    /// Everything the row says, line breaks taken back out.
    #[cfg(test)]
    fn text(&self) -> String {
        let mut s = self.lines.join(" ");
        if self.note_lines.is_empty() {
            s.push_str(&self.note);
        } else {
            s.push(' ');
            s.push_str(&self.note_lines.join(" "));
        }
        s
    }
}

/// What a menu row stands for: an action to submit, or a spell to walk
/// through the casting flow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DisplayEntry {


    /// Index into `LegalActions::actions`.
    Direct(usize),
    /// Index into `LegalActions::castable_spells`.
    Cast(usize),
    /// Index into `LegalActions::activatable_abilities`.
    Ability(usize),
}

/// One row of a menu: its text, and the objects that make it the choice it
/// is.
///
/// The text is shown whole. It used to be clipped to the pane in three
/// regions (a head and tail that named objects, prose in between that could
/// be eaten), and every clip strategy lost something a real game turned out
/// to need: the target (#36, #80), the source (#257), the description (#258),
/// and finally the third card of a "Bottom A, B, C" row, which is what told
/// 14 of 25 bottoming options apart (issue #318). A row that does not fit
/// its line now wraps onto the next, under a hanging indent, and nothing on
/// it is ever cut.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub(crate) struct MenuLabel {
    text: String,
    /// The objects that give this row its identity, in a fixed order:
    /// source, then each target, then the sacrifice. Two rows with the same
    /// ids are interchangeable; two rows with different ids are not, however
    /// alike they read (issue #257).
    ids: Vec<u64>,
    /// Where in `text` each of `ids` is named: the byte offset just past
    /// that object's name, so an id added to tell two rows apart sits next
    /// to the name it identifies. An id with no entry here goes at the end
    /// of the row. Everything went at the end once, and the source's id —
    /// which is what differs between two Avacynian Priests — landed right
    /// after the TARGET's name and read as the target's (issue #619).
    anchors: Vec<usize>,
}

impl MenuLabel {
    /// A row with nothing to tell apart.
    fn plain(s: impl Into<String>) -> Self {
        MenuLabel { text: s.into(), ..MenuLabel::default() }
    }

    pub(crate) fn full(&self) -> String {
        self.text.clone()
    }
}


/// Display width of `s` in terminal columns.
fn str_cols(s: &str) -> usize {
    s.chars().map(col_width).sum()
}

/// One line of a full-screen info view (`l`/`g`/`e`), carrying just enough
/// styling for the shared pager to render it (issues #101/#102).
#[derive(Debug)]
enum InfoLine {
    Plain(String),
    Bold(String),
    Dim(String),
    /// Indented card line rendered through `print_with_mana`.
    Mana(String),
}

/// A card the reference panel shows: the data of the face it is showing —
/// the back face for a transformed permanent (issue #238) — and whether the
/// card prints `*`/`*`, so the panel never renders the engine's `Some(0)`
/// creature sentinel as a printed P/T (issue #267).
struct CardRef {
    data: mtg_engine::cards::CardData,
    star_pt: bool,
    /// The face a double-faced card is NOT showing, printed under the one
    /// it is. A Mayor of Avabruck in hand is also a Howlpack Alpha waiting
    /// for a quiet turn, and a player deciding whether to cast a spell this
    /// turn needs to read what it becomes; the panel used to say nothing
    /// about the other face of any DFC.
    other_face: Option<mtg_engine::cards::CardData>,
}

pub struct CliPlayer {
    name: String,
    /// When set, auto-pass priority until the specified condition.
    pass_mode: Option<PassMode>,
    /// Filter string for the card reference panel.
    card_filter: String,
    /// Auto-pass was just engaged, declining this many spells, abilities and
    /// land plays: said on the NEXT menu shown. Pressing 'f' answers the
    /// current one immediately, so its confirmation has nowhere to go but
    /// forward — and without it engaging auto-pass produced no feedback at
    /// all (issue #296).
    ///
    /// Kept as the count, not as finished text, because what the sentence
    /// has to say depends on whether auto-pass is still on when it is
    /// shown. The next menu is often the one it stopped at — or the one
    /// after the attack prompt that switched it off — and a notice composed
    /// at the keypress told that screen auto-pass was on (issue #618).
    pending_autopass: Option<usize>,
}

impl CliPlayer {
    #[must_use]
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            pass_mode: None,
            card_filter: String::new(),
            pending_autopass: None,
        }
    }

    /// How many things auto-pass declines at `actions`: one per land, per
    /// spell and per ability — not one per offered action. The engine
    /// offers one `CastSpell` per target, so one Geistflame with seven
    /// legal targets was reported as seven declined actions (issue #618).
    fn declined_by_auto_pass(actions: &[Action]) -> usize {
        let mut seen: std::collections::HashSet<(u8, u64, usize)> = std::collections::HashSet::new();
        for a in actions {
            let key = match a {
                Action::PlayLand { object_id } => (0, object_id.0, 0),
                Action::CastSpell { object_id, .. } => (1, object_id.0, 0),
                Action::ActivateAbility { object_id, ability_index, .. } =>
                    (2, object_id.0, *ability_index),
                _ => continue,
            };
            seen.insert(key);
        }
        seen.len()
    }

    /// The line the first menu after engaging auto-pass shows, worded for
    /// whether auto-pass is still on at that menu. `None` when there is
    /// nothing left worth saying.
    ///
    /// "Main Phase 1" is joined by a no-break space: wrapped at the ordinary
    /// one, the "1." began a line and read as a numbered list item (issue
    /// #618).
    fn auto_pass_notice(declined: usize, still_on: bool) -> Option<String> {
        const MAIN_1: &str = "Main Phase\u{a0}1";
        let what = |n: usize| format!("{n} spell{}/abilit{}/land play{}",
            if n == 1 { "" } else { "s" }, if n == 1 { "y" } else { "ies" },
            if n == 1 { "" } else { "s" });
        match (still_on, declined) {
            (true, 0) => Some(format!("Auto-pass on — passing to your next {MAIN_1}. \
                                       Press f again to turn it off.")),
            (true, n) => Some(format!("Auto-pass on — it declined {} at that prompt, and \
                                       passes to your next {MAIN_1}. Press f again to turn \
                                       it off.", what(n))),
            (false, 0) => None,
            (false, n) => Some(format!("Auto-pass has stopped. When it was turned on it \
                                        declined {}.", what(n))),
        }
    }

    // ── Pass mode logic ─────────────────────────────────────────────

    /// A decision that is not a priority offer — a discard, a target, a
    /// may — ends auto-pass, as it does on the page ("you are asked
    /// something") and for the LLM seat's pass-until ("this is not a
    /// priority pass"). The CLI answered a cleanup discard with auto-pass
    /// still on and passed the whole of the next turn (#799).
    fn end_pass_mode_unless_priority(&mut self, legal: &mtg_engine::engine::LegalActions) {
        if !legal.actions.iter().any(|a| matches!(a, Action::PassPriority)) {
            self.pass_mode = None;
        }
    }

    /// The pass mode 'f' would engage at the current prompt.
    fn new_pass_mode(view: &GameView) -> PassMode {
        PassMode::UntilNextTurn {
            activated_turn: view.turn_number,
            before_our_main: view.active_player == view.you
                && matches!(view.step, Step::Untap | Step::Upkeep | Step::Draw),
        }
    }

    /// Decide what pressing 'f' does at the current prompt: the pass mode to
    /// engage, or the reason the current prompt already breaks — engaging
    /// there would pass over a decision auto-pass promises to stop for
    /// (issue #48). One predicate for both questions, so the refusal names
    /// the clause that actually blocked engagement rather than the first
    /// actionable-looking row on the menu (issue #294).
    fn try_engage_auto_pass(
        view: &GameView,
        legal: &mtg_engine::engine::LegalActions,
    ) -> Result<PassMode, BreakReason> {
        let mode = Self::new_pass_mode(view);
        match Self::should_break_pass(view, legal, &mode) {
            Some(reason) => Err(reason),
            None => Ok(mode),
        }
    }

    /// Why the current pass mode should stop and hand control back, or
    /// `None` to keep passing.
    ///
    /// The set of stops is the one `.claude/commands/play-cli.md` documents.
    /// Two of them used to be wider than their own rationale: the
    /// declare-attackers stop tested whether the opponent merely CONTROLLED
    /// a creature rather than whether one was attacking, and the
    /// postcombat-main stop ("so the player can use removal on damaged
    /// creatures" — a your-turn rationale) had no player test at all, so
    /// auto-pass engaged on the opponent's turn died at THEIR main phase 2,
    /// a phase and a turn short of where it was going (issue #295).
    fn should_break_pass(
        view: &GameView,
        legal: &mtg_engine::engine::LegalActions,
        mode: &PassMode,
    ) -> Option<BreakReason> {
        match mode {
            PassMode::UntilNextTurn { activated_turn, before_our_main } => {
                // "Our next Main Phase 1" is this turn's when 'f' was pressed
                // before it, and a later turn's otherwise (issue #45 — the
                // spell/ability clauses below used to require a strictly
                // later turn, silently skipping a same-turn castable spell).
                let reached_target_turn = view.turn_number > *activated_turn
                    || (*before_our_main && view.turn_number == *activated_turn);
                let our_turn = view.active_player == view.you;

                // A land drop is never auto-passed, whatever the turn: once
                // per turn and free, a land play is always worth stopping
                // for (issue #39).
                if legal.actions.iter().any(|a| matches!(a, Action::PlayLand { .. })) {
                    return Some(BreakReason::LandPlay);
                }

                // Break at our precombat main once we reach the target turn.
                if our_turn && reached_target_turn && view.step == Step::PrecombatMain {
                    return Some(BreakReason::TargetMainPhase);
                }

                // Break on our turn if we have meaningful actions (cast
                // spells, activate non-mana abilities) — even outside a main
                // phase.
                if our_turn && reached_target_turn {
                    let has_meaningful = legal.actions.iter().any(|a| matches!(a,
                        Action::PlayLand { .. }
                        | Action::CastSpell { .. }
                        | Action::ActivateAbility { .. }
                    ));
                    if has_meaningful {
                        return Some(BreakReason::MeaningfulAction);
                    }
                }

                // Break if something is on the stack AND we have a meaningful
                // response (not just pass/concede/mana abilities).
                if !view.stack.is_empty() {
                    let has_response = legal.actions.iter().any(|a| !matches!(a,
                        Action::PassPriority | Action::Concede | Action::ActivateManaAbility { .. }
                    ));
                    if has_response {
                        return Some(BreakReason::StackResponse);
                    }
                }

                // Break at the opponent's DeclareAttackers only if they are
                // actually attacking. Testing "controls a creature" stopped
                // auto-pass at a combat where the opponent had declared no
                // attackers at all, on a menu offering pass, a mana ability
                // and concede (issue #295).
                if !our_turn && view.step == Step::DeclareAttackers {
                    let under_attack = view.battlefield.iter().any(|p| {
                        p.controller != view.you && p.attacking.is_some()
                    });
                    if under_attack {
                        return Some(BreakReason::Attackers);
                    }
                }

                // Break when an attacker of ours is blocked: the window
                // before damage is the one a pump spell is for, and the LLM
                // seat's pass-until already stops here (#798).
                if our_turn && view.step == Step::DeclareBlockers
                    && view.battlefield.iter().any(|p| p.controller == view.you
                        && p.attacking.is_some() && p.blocked)
                {
                    return Some(BreakReason::Blocked);
                }

                // Break after combat ends so the player can use removal or
                // burn on damaged creatures — which is a reason about their
                // OWN postcombat main, not the opponent's.
                if our_turn && view.step == Step::PostcombatMain {
                    return Some(BreakReason::YourPostcombatMain);
                }

                // The target Main Phase 1 went by without a menu: one with
                // only Pass on offer is passed by the engine, or by this
                // seat, and auto-pass ran on into the next turn passing what
                // it would have shown (#972). The first priority after it
                // ends it — later that turn, or on the opponent's turn after
                // it (two players alternate: the turn before theirs was ours).
                let before_main = matches!(view.step, Step::Untap | Step::Upkeep | Step::Draw);
                let prev = view.turn_number.saturating_sub(1);
                let ours_went_by = prev > *activated_turn || (*before_our_main && prev == *activated_turn);
                if (our_turn && reached_target_turn && !before_main) || (!our_turn && ours_went_by) {
                    return Some(BreakReason::TargetMainPassed);
                }

                None
            }
        }
    }

    // ── Text wrapping ──────────────────────────────────────────────

    /// Word-wrap a string to fit within `width` characters.
    /// Returns a Vec of lines. Breaks at spaces when possible,
    /// falls back to hard break if a single word exceeds the width.
    /// One LOG entry as rows of at most `width` columns: the first row at
    /// full width, the rest indented two and wrapped once at the narrower
    /// width.
    ///
    /// The rest used to be wrapped at full width and then each continuation
    /// row wrapped *again* at the indented width, so any first-pass row one
    /// or two columns too long for its indent split into a long piece and a
    /// one-word orphan — "damage" and "on" on rows of their own (#705).
    fn wrap_log_entry(entry: &str, width: usize) -> Vec<String> {
        const INDENT: &str = "  ";
        if str_cols(entry) <= width { // columns, as word_wrap measures (#1027)
            return vec![entry.to_string()];
        }
        let mut rows = Self::word_wrap(entry, width);
        let first = rows.remove(0);
        let rest = entry[first.len()..].trim_start_matches(' ');
        let mut out = vec![first];
        out.extend(Self::word_wrap(rest, width.saturating_sub(INDENT.len()))
            .into_iter().map(|l| format!("{INDENT}{l}")));
        out
    }

    /// Wrap `text` to rows of at most `width` display COLUMNS, at spaces
    /// where it can. It counted characters, so a quoted run of wide
    /// characters — 20 x 一 typed at the mulligan — made a row of 96
    /// columns in a 57-column pane, printed over the border into the CARDS
    /// pane; every caller (the prompt block, notices, rule titles) took it
    /// on trust (#1027, the root of #1020's escape).
    fn word_wrap(text: &str, width: usize) -> Vec<String> {
        if width == 0 { return vec![text.to_string()]; }
        // The byte end of the longest prefix of `s` at most `cols` wide,
        // and never empty: one character wider than the row is cut alone
        // rather than looped on.
        let prefix_end = |s: &str, cols: usize| -> usize {
            let mut used = 0;
            for (i, ch) in s.char_indices() {
                used += col_width(ch);
                if used > cols {
                    return if i == 0 { ch.len_utf8() } else { i };
                }
            }
            s.len()
        };
        let mut lines = Vec::new();
        let mut remaining = text;
        while !remaining.is_empty() {
            if str_cols(remaining) <= width {
                lines.push(remaining.to_string());
                break;
            }
            let hard_end = prefix_end(remaining, width);
            // Look for the last space within the width — including a space
            // just past it, which ends a row of exactly `width`. Without it
            // "… on Olivia Voldaren (#101)" at 39 columns broke before
            // "Voldaren", which fitted (#705).
            let probe_end = prefix_end(remaining, width + 1);
            let break_at = remaining[..probe_end].rfind(' ')
                .filter(|&at| str_cols(&remaining[..at]) <= width)
                .unwrap_or(hard_end); // no space — hard break
            if break_at == 0 {
                // Edge case: space at position 0 or single huge word.
                let (line, rest) = remaining.split_at(hard_end);
                lines.push(line.to_string());
                remaining = rest;
            } else {
                let (line, rest) = remaining.split_at(break_at);
                lines.push(line.to_string());
                // Skip the space at the break point.
                remaining = rest.strip_prefix(' ').unwrap_or(rest);
            }
        }
        lines
    }

    // ── Mana coloring ─────────────────────────────────────────────

    /// Map a mana symbol character to its background color.
    fn mana_bg_color(ch: char) -> Option<Color> {
        match ch {
            'W' => Some(Color::AnsiValue(255)), // white
            'U' => Some(Color::AnsiValue(75)),  // blue
            'B' => Some(Color::AnsiValue(244)), // grey
            'R' => Some(Color::AnsiValue(203)), // salmon
            'G' => Some(Color::AnsiValue(71)),  // forest green
            _ => None,
        }
    }

    /// Map a basic land name to its mana background color.
    fn basic_land_bg(name: &str) -> Option<Color> {
        match name {
            "Plains" => Self::mana_bg_color('W'),
            "Island" => Self::mana_bg_color('U'),
            "Swamp" => Self::mana_bg_color('B'),
            "Mountain" => Self::mana_bg_color('R'),
            "Forest" => Self::mana_bg_color('G'),
            _ => None,
        }
    }

    /// Print a string to `out`, coloring mana symbols like {R}, {W}, etc.
    /// with colored backgrounds and black text.
    /// Non-mana text is printed with `default_color` (or reset if None).
    fn print_with_mana(out: &mut impl Write, text: &str, default_color: Option<Color>) {
        let mut chars = text.chars().peekable();
        let mut buf = String::new();

        while let Some(ch) = chars.next() {
            if ch == '{' {
                let sym = chars.peek().copied();
                if let Some(s) = sym {
                    let mut lookahead = chars.clone();
                    lookahead.next();
                    if lookahead.peek() == Some(&'}') {
                        if let Some(bg) = Self::mana_bg_color(s) {
                            // Flush buffered text first
                            if !buf.is_empty() {
                                if let Some(c) = default_color {
                                    let _ = execute!(out, SetForegroundColor(c), Print(buf.as_str()), ResetColor);
                                } else {
                                    let _ = execute!(out, Print(buf.as_str()));
                                }
                                buf.clear();
                            }
                            // Reset all attributes before/after to avoid bold/dim bleeding into background
                            let _ = execute!(out, SetAttribute(Attribute::Reset),
                                SetBackgroundColor(bg), SetForegroundColor(Color::Black),
                                Print(format!("{{{s}}}")),
                                SetAttribute(Attribute::Reset));
                            chars.next(); // skip symbol
                            chars.next(); // skip '}'
                            continue;
                        }
                    }
                }
            }
            buf.push(ch);
        }
        // Flush remaining
        if !buf.is_empty() {
            if let Some(c) = default_color {
                let _ = execute!(out, SetForegroundColor(c), Print(buf.as_str()), ResetColor);
            } else {
                let _ = execute!(out, Print(buf.as_str()));
            }
        }
    }

    /// Print an action label, coloring mana symbols and basic land names.
    fn print_action_label(out: &mut io::Stdout, label: &str) {
        for (text, land) in Self::land_segments(label) {
            match land.and_then(Self::mana_bg_color) {
                Some(bg) => {
                    let _ = execute!(out, SetBackgroundColor(bg), SetForegroundColor(Color::Black),
                        Print(text), SetAttribute(Attribute::Reset));
                }
                None => Self::print_with_mana(out, &text, None),
            }
        }
    }

    /// Split a label into runs, each basic land name on its own with the
    /// mana symbol of its color; everything else carries `None`.
    ///
    /// EVERY basic land in the label, not the first one: "Cast Mayor of
    /// Avabruck (tap Forest, Plains)" used to color the Plains and leave the
    /// Forest plain, because the search stopped at the first name that
    /// matched in Plains-Island-Swamp-Mountain-Forest order. A name counts
    /// only as a whole word, so a card whose name contains one is not
    /// half-painted.
    fn land_segments(label: &str) -> Vec<(String, Option<char>)> {
        const BASIC_LANDS: &[(&str, char)] = &[
            ("Plains", 'W'), ("Island", 'U'), ("Swamp", 'B'),
            ("Mountain", 'R'), ("Forest", 'G'),
        ];
        let is_word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
        let mut segments: Vec<(String, Option<char>)> = Vec::new();
        let mut rest = label;
        while !rest.is_empty() {
            // The earliest whole-word basic land name in what is left.
            let next = BASIC_LANDS.iter()
                .filter_map(|&(name, sym)| {
                    rest.match_indices(name)
                        .find(|&(pos, _)| {
                            !is_word(rest[..pos].chars().next_back())
                                && !is_word(rest[pos + name.len()..].chars().next())
                        })
                        .map(|(pos, _)| (pos, name, sym))
                })
                .min_by_key(|&(pos, _, _)| pos);
            match next {
                Some((pos, name, sym)) => {
                    if pos > 0 {
                        segments.push((rest[..pos].to_string(), None));
                    }
                    segments.push((name.to_string(), Some(sym)));
                    rest = &rest[pos + name.len()..];
                }
                None => {
                    segments.push((rest.to_string(), None));
                    rest = "";
                }
            }
        }
        segments
    }

    // ── Rendering ──────────────────────────────────────────────────

    /// Draw a frame with no action menu.
    ///
    /// Deliberately menu-less: a caller that hands a menu to a renderer it
    /// cannot page from draws a live "m = next page" marker over a control
    /// it does not implement, which is how three target choosers came to
    /// advertise a key that answered "Invalid input 'm'" (issue #261). A
    /// menu goes through `render_paged`, which hands back how many rows it
    /// drew.
    fn render(view: &GameView, message: Option<&str>, log: &[String], card_filter: &str, pass_mode_label: Option<&str>) {
        let _ = Self::render_paged_noticed(view, None, message, None, log, card_filter, pass_mode_label, 0, 0);
    }

    /// `render`, for a caller that goes on to draw its own question under the
    /// rule and needs `reserve_below` rows left for it.
    ///
    /// The two combat prompts append an eligible-creature list, its paging
    /// marker and its hints below the heading, and the board above must give
    /// those rows up rather than the list being budgeted out of existence:
    /// at 70x20 DECLARE ATTACKERS printed "Eligible attackers:" with nothing
    /// under it and still took an irreversible declaration (#352).
    fn render_reserving(view: &GameView, message: Option<&str>, log: &[String], reserve_below: usize) {
        let _ = Self::render_paged_noticed(view, None, message, None, log, "", None, 0, reserve_below);
    }

    /// Blank the middle panel's part of one row, keeping the frame.
    ///
    /// On a pane too short for the whole frame the prompt block is anchored
    /// to the bottom and drawn OVER the board, so its rows can still hold
    /// what the board wrote there — a 20-row pane showed "0: Keep opening
    /// hand} 2/2" (issue #260).
    fn clear_mid_row(out: &mut io::Stdout, mid_col: u16, right_sep_col: u16,
                     has_right: bool, row: u16) {
        clear_cols(out, mid_col, row, usize::from(right_sep_col.saturating_sub(mid_col)));
        if has_right {
            let _ = execute!(out, cursor::MoveTo(right_sep_col, row),
                SetAttribute(Attribute::Dim), Print("│"), SetAttribute(Attribute::Reset));
        }
    }

    /// Blank the middle panel from `from` to the foot of the screen, keeping
    /// the frame, before a prompt draws its own question over the board.
    ///
    /// The anchored block is drawn OVER the board (#260), so a prompt row
    /// shorter than the board row under it leaves that row's tail on screen.
    /// The menu path clears row by row as it draws; the combat prompts draw a
    /// list of unknown height and clear the whole foot up front (#352).
    fn clear_mid_from(out: &mut io::Stdout, from: u16) {
        let (term_w, term_h) = terminal::size().unwrap_or((100, 30));
        let w = term_w as usize;
        let has_right = w >= Self::CARD_SEARCH_MIN_COLS;
        let mid_col = u16::try_from(w / 5 + 1).unwrap_or(u16::MAX);
        let sep = u16::try_from(Self::middle_panel_edge_at(w)).unwrap_or(u16::MAX);
        for row in from..term_h {
            Self::clear_mid_row(out, mid_col, sep, has_right, row);
        }
    }

    /// Which slice of a menu fits: `(offset, shown, paged)`.
    ///
    /// Pulled out of the pager so the arithmetic is testable without a
    /// terminal, and so the one prompt that could page and the ones that
    /// could not stop disagreeing about it (#96, #261).
    #[cfg(test)]
    fn menu_page(len: usize, avail: usize, offset: usize) -> (usize, usize, bool) {
        Self::menu_page_lines(&vec![1; len], avail, offset, 1)
    }


    /// `menu_page` for rows of uneven height: `heights[i]` is the number of
    /// lines row `i` takes once wrapped (issue #318). The page is as many
    /// whole rows from `offset` as fit in `avail` lines — always at least
    /// one, so a row taller than the pane still shows what it can rather
    /// than nothing — with `marker_h` lines kept for the "… showing" marker
    /// whenever the menu does not fit whole. The marker wraps like any other
    /// row, so how many lines it needs is the caller's to measure.
    fn menu_page_lines(heights: &[usize], avail: usize, offset: usize, marker_h: usize) -> (usize, usize, bool) {
        let len = heights.len();
        // A list that fits whole is shown whole, from its top, whatever
        // offset a `p` or a page kept across a resize left behind: its
        // block reserves no marker row (#961), so a page of it would not fit.
        let offset = if heights.iter().sum::<usize>() <= avail { 0 } else { offset.min(len.saturating_sub(1)) };
        let remaining: usize = heights[offset..].iter().sum();
        let paged = offset > 0 || remaining > avail;
        let budget = if paged { avail.saturating_sub(marker_h).max(1) } else { avail };
        let mut shown = 0;
        let mut used = 0;
        for &h in &heights[offset..] {
            if shown > 0 && used + h > budget {
                break;
            }
            used += h;
            shown += 1;
        }
        (offset, shown, paged)
    }

    /// A prompt's heading, split into the label its rule carries and the
    /// question that goes under it.
    ///
    /// A horizontal rule is one line by construction: a rule wrapped over
    /// three lines put "Delver of Secrets: reveal Delver of Secrets from
    /// the top of your library? (not an instant or sorcery -- no
    /// transform)" through the middle of the frame, and the question a
    /// player has to read was spliced between two box rules. Nothing that
    /// has to be READ goes inside a rule now: the rule names the prompt and
    /// the words go below it, where they wrap like any other pane row.
    ///
    /// The label is the part before the first ": " when that is short
    /// enough to be a name — which is the convention the card prompts
    /// follow ("Civilized Scholar: choose a card to discard") — and the
    /// engine's own upper-case context lines ("MAIN PHASE 1", "DECLARE
    /// ATTACKERS") pass through whole. Anything else is labelled by kind,
    /// and the whole heading goes below.
    fn rule_title(message: &str, width: usize) -> (String, Option<String>) {
        let msg = message.trim();
        if str_cols(msg) <= width {
            return (msg.to_string(), None);
        }
        if let Some((head, rest)) = msg.split_once(": ") {
            let rest = rest.trim();
            if !head.is_empty() && str_cols(head) <= width && !rest.is_empty() {
                return (head.to_string(), Some(rest.to_string()));
            }
        }
        ("CHOICE".to_string(), Some(msg.to_string()))
    }

    /// A pane row too wide for the panel, laid out as several: the first
    /// line keeps the row's own leading indent and every continuation lines
    /// up under it.
    ///
    /// The chrome under a menu — the paging marker, the hint line — used to
    /// be cut at the panel edge (issue #53) or, in the combat panes, printed
    /// at full length straight over the border and into the card panel. A
    /// row of a menu has wrapped since issue #318; the rows that describe
    /// the menu wrap the same way.
    fn wrap_indented(text: &str, width: usize) -> Vec<String> {
        let trimmed = text.trim_start_matches(' ');
        let indent_n = text.chars().count() - trimmed.chars().count();
        let indent = " ".repeat(indent_n);
        Self::word_wrap(trimmed, width.saturating_sub(indent_n))
            .into_iter().map(|l| format!("{indent}{l}")).collect()
    }

    /// The "… showing a-b of 0-n" row, in one place: every pane that pages
    /// says the same thing, and `marker_lines` can measure it before the
    /// page that will be shown is known.
    fn page_marker(offset: usize, shown: usize, last: usize, keys: &str) -> String {
        format!("  \u{2026} showing {}-{} of 0-{} \u{2014} {keys}",
            offset, offset + shown.saturating_sub(1), last)
    }

    /// How many lines that row takes at its widest, so a page can reserve
    /// them before it knows which page it is.
    fn marker_lines(last: usize, keys: &str, width: usize) -> usize {
        Self::wrap_indented(&Self::page_marker(last, 1, last, keys), width).len()
    }

    /// The rows a list's least reservation takes: its `floor` and the
    /// "… showing" marker under it, or, when the whole list fits in the
    /// floor, just the list. A list that fits is never paged and draws no
    /// marker, and the rows reserved for one sat blank under the input row
    /// while the board above was cut (#961).
    fn list_reservation(heights: &[usize], floor: usize, marker_h: usize) -> usize {
        let whole: usize = heights.iter().sum();
        if whole <= floor { whole } else { floor + marker_h }
    }

    /// What `m` does: the next page, wrapping to the top at the end. One
    /// definition, so every menu that draws the marker means the same thing
    /// by it.
    fn next_menu_offset(offset: usize, shown: usize, len: usize) -> usize {
        if offset + shown >= len { 0 } else { offset + shown }
    }

    /// What `p` does: the page that ends just above `offset` — as many
    /// whole rows as fit in the marker-less budget, walking back — or, from
    /// the top, the last page.
    ///
    /// Paging used to be forward-only, so overshooting a 253-name list meant
    /// pressing `m` eleven more times to come back around (issue #255). It
    /// then stepped back by a fixed page size, which rows of uneven height
    /// made a guess; measured in lines it is exact (issue #318). A list
    /// that fits `avail` whole has one page, the top (#961).
    fn prev_menu_offset_lines(heights: &[usize], avail: usize, offset: usize, marker_h: usize) -> usize {

        let len = heights.len();
        if len == 0 || heights.iter().sum::<usize>() <= avail {
            return 0;
        }
        let budget = avail.saturating_sub(marker_h).max(1);
        let end = if offset == 0 || offset > len { len } else { offset };
        let mut start = end;
        let mut used = 0;
        while start > 0 {
            let h = heights[start - 1];
            if start < end && used + h > budget {
                break;
            }
            used += h;
            start -= 1;
        }
        start
    }


    /// `render`, starting the action menu at `menu_offset` (issue #96 — a
    /// menu longer than the pane is paged with 'm', not guessed at).
    /// Returns the page it drew, so the caller can page from it exactly.
    fn render_paged(view: &GameView, actions: Option<&[MenuLabel]>, message: Option<&str>, log: &[String], card_filter: &str, pass_mode_label: Option<&str>, menu_offset: usize) -> MenuPage {
        Self::render_paged_noticed(view, actions, message, None, log, card_filter, pass_mode_label, menu_offset, 0)
    }

    /// `render_paged` with a notice: one line of feedback about the last
    /// keystroke, drawn under the prompt's own heading rather than in place
    /// of it.
    ///
    /// The notice used to REPLACE the heading (`notice.or(context)`), so at
    /// a mandatory prompt — the one kind with no "pass" to fall back on —
    /// a refused keystroke took the question off the screen and left the
    /// player looking at "0: Yes / 1: No" with nothing saying what was
    /// being asked.
    #[allow(clippy::too_many_arguments)]
    fn render_paged_noticed(view: &GameView, actions: Option<&[MenuLabel]>, message: Option<&str>, notice: Option<&str>, log: &[String], card_filter: &str, pass_mode_label: Option<&str>, menu_offset: usize, reserve_below: usize) -> MenuPage {
        // The frame is about to be redrawn: the work it was waiting on is done.
        stop_working();

        let mut out = stdout();
        clear_frame(&mut out);

        let (term_w, term_h) = terminal::size().unwrap_or((100, 30));
        let w = term_w as usize;
        let h = term_h as usize;

        // 3-column layout: left (stack+log), middle (game), right (card reference)
        let has_right = w >= Self::CARD_SEARCH_MIN_COLS;
        let gutter_w: usize = w / 5; // 20% each gutter
        let left_w: usize = gutter_w;
        let right_w: usize = if has_right { gutter_w } else { 0 };
        let mid_w = w.saturating_sub(left_w + right_w + if has_right { 2 } else { 1 });
        let mid_col = u16::try_from(left_w + 1).unwrap_or(u16::MAX);
        let right_sep_col = u16::try_from(left_w + 1 + mid_w).unwrap_or(u16::MAX);
        let right_col = if has_right { right_sep_col + 1 } else { 0 };

        // ── Draw vertical separators ──
        for r in 0..h {
            let _ = execute!(out, cursor::MoveTo(u16::try_from(left_w).unwrap_or(u16::MAX), u16::try_from(r).unwrap_or(u16::MAX)),
                SetAttribute(Attribute::Dim), Print("│"), SetAttribute(Attribute::Reset));
        }
        if has_right {
            for r in 0..h {
                let _ = execute!(out, cursor::MoveTo(right_sep_col, u16::try_from(r).unwrap_or(u16::MAX)),
                    SetAttribute(Attribute::Dim), Print("│"), SetAttribute(Attribute::Reset));
            }
        }

        // ── Left panel: STACK (top 1/3) + LOG (bottom 2/3) ──
        let stack_h = h / 3;
        let log_start = stack_h;

        // Stack
        let stack_label = "─── STACK ";
        let stack_line = format!("{}{}", stack_label, "─".repeat(left_w.saturating_sub(stack_label.chars().count())));
        let _ = execute!(out, cursor::MoveTo(0, 0),
            SetAttribute(Attribute::Dim), Print(&stack_line), SetAttribute(Attribute::Reset));
        let _ = execute!(out, cursor::MoveTo(u16::try_from(left_w).unwrap_or(u16::MAX), 0),
            SetAttribute(Attribute::Dim), Print("┤"), SetAttribute(Attribute::Reset));
        if view.stack.is_empty() {
            let _ = execute!(out, cursor::MoveTo(1, 1),
                SetAttribute(Attribute::Dim), Print("(empty)"), SetAttribute(Attribute::Reset));
        } else {
            let max_w = left_w.saturating_sub(1);
            let body_h = stack_h.saturating_sub(1);
            let (rows, marker) = Self::stack_pane_rows(view, max_w, body_h);
            for (i, (line, dim)) in rows.iter().enumerate() {
                let row = u16::try_from(i + 1).unwrap_or(u16::MAX);
                if *dim {
                    let _ = execute!(out, cursor::MoveTo(1, row),
                        SetAttribute(Attribute::Dim), Print(line), SetAttribute(Attribute::Reset));
                } else {
                    let _ = execute!(out, cursor::MoveTo(1, row), Print(line));
                }
            }
            if let Some(marker) = marker {
                let _ = execute!(out,
                    cursor::MoveTo(1, u16::try_from(body_h).unwrap_or(u16::MAX)),
                    SetAttribute(Attribute::Dim), Print(marker), SetAttribute(Attribute::Reset));
            }
        }

        // Log separator with label
        let log_label = "─── LOG ";
        let log_line = format!("{}{}", log_label, "─".repeat(left_w.saturating_sub(log_label.chars().count())));
        let _ = execute!(out, cursor::MoveTo(0, u16::try_from(log_start).unwrap_or(u16::MAX)),
            SetAttribute(Attribute::Dim), Print(&log_line), SetAttribute(Attribute::Reset));
        let _ = execute!(out, cursor::MoveTo(u16::try_from(left_w).unwrap_or(u16::MAX), u16::try_from(log_start).unwrap_or(u16::MAX)),
            SetAttribute(Attribute::Dim), Print("┤"), SetAttribute(Attribute::Reset));
        if !log.is_empty() {
            let log_visible = h.saturating_sub(log_start + 2);
            let max_chars = left_w.saturating_sub(1);
            // Wrap log entries that are too long for the panel.
            // Continuation lines get a 2-space indent.
            let wrapped: Vec<String> = log.iter()
                .flat_map(|entry| Self::wrap_log_entry(entry, max_chars))
                .collect();
            let start = if wrapped.len() > log_visible { wrapped.len() - log_visible } else { 0 };
            for (i, line) in wrapped[start..].iter().enumerate() {
                let r = u16::try_from(log_start + 1 + i).unwrap_or(u16::MAX);
                if r >= term_h - 1 { break; }
                let _ = execute!(out, cursor::MoveTo(1, r),
                    SetAttribute(Attribute::Dim), Print(line), SetAttribute(Attribute::Reset));
            }
        }

        // ── Middle panel: main game ──
        let mut row: u16 = 0;
        let step_name = Self::step_name(view);

        let pass_label = pass_mode_label.map(|l| format!(" [{l}]")).unwrap_or_default();
        let status = Self::status_text(view, step_name);
        // The header is two runs sharing the panel's width: unbounded, it ran
        // past the border and the terminal soft-wrapped the tail onto the
        // STACK/LOG pane below (#350).
        let header = Self::header_runs(&status, &pass_label, mid_w);
        let _ = execute!(out, cursor::MoveTo(mid_col, row),
            SetAttribute(Attribute::Bold), Print(&header[0]), SetAttribute(Attribute::Reset));
        if !header[1].is_empty() {
            let _ = execute!(out, SetForegroundColor(Color::Yellow), Print(&header[1]), ResetColor);
        }
        row += 1;

        // Compute stats
        let your_gy: usize = view.graveyards.iter()
            .filter(|(pid, _)| *pid == view.you)
            .map(|(_, cards)| cards.len()).sum();
        let your_exile: usize = view.exile.iter()
            .filter(|c| c.owner == view.you).count();

        let is_your_turn = view.active_player == view.you;
        let your_caret = if is_your_turn { "▸ " } else { "  " };

        // `Ncast`: the spells each side has cast this turn, which a werewolf
        // transforms on at the next upkeep and no zone shows (#832).
        let your_line = |gap: &str| format!("{your_caret}You: {}hp{gap}{}lib{gap}{}gy{gap}{}ex{gap}{}hand{gap}{}cast",
            view.your_life, view.your_library_size, your_gy, your_exile, view.your_hand.len(),
            Self::spells_cast_this_turn(view, true));

        // The prompt block's least height, measured before the board is
        // drawn: the block is anchored at `h - min_block` when the board
        // runs long, and the board and hand budget their rows against that
        // line rather than being painted over by it.
        let min_block = Self::prompt_block_min_rows(
            message, notice, actions, has_right, mid_w, h, reserve_below);
        // The first row the anchored block may claim.
        let block_floor = h.saturating_sub(min_block);

        // ── BATTLEFIELD section (combined) ──
        let bf_line = Self::battlefield_rule(view, mid_w);
        let _ = execute!(out, cursor::MoveTo(mid_col, row),
            SetAttribute(Attribute::Dim), Print(&bf_line), SetAttribute(Attribute::Reset));
        let _ = execute!(out, cursor::MoveTo(u16::try_from(left_w).unwrap_or(u16::MAX), row),
            SetAttribute(Attribute::Dim), Print("├"), SetAttribute(Attribute::Reset));
        row += 1;

        // Both sides are built before either is drawn, so the rows the frame
        // has above the prompt block can be shared out between them and the
        // hand. Printed whole, a tall side ran under the block, and what the
        // block painted over was always the bottom of the board: the
        // player's own creatures, lands, life line and hand (#774).
        let opp_perms: Vec<&PermanentView> = view.battlefield.iter()
            .filter(|p| p.controller != view.you).collect();
        let your_perms: Vec<&PermanentView> = view.battlefield.iter()
            .filter(|p| p.controller == view.you).collect();
        let opp_bf = Self::battlefield_rows(&opp_perms, Color::Red, mid_w, &view.battlefield, false, view.you);
        let your_bf = Self::battlefield_rows(&your_perms, Color::Green, mid_w, &view.battlefield, true, view.you);
        let has_mana = !view.your_mana_pool.is_empty();
        let hand_rows = view.your_hand.len().max(1) + usize::from(has_mana);
        // Over the two sides, the opponent's status line; under them, the
        // divider, your status line and the hand's rule, which are never
        // given up.
        let board_budget = block_floor.saturating_sub(row as usize + 1 + 3);
        let limits = if opp_bf.len() + your_bf.len() + hand_rows <= board_budget {
            vec![opp_bf.len(), your_bf.len(), hand_rows]
        } else {
            Self::share_rows(&[opp_bf.len(), your_bf.len(), hand_rows], board_budget)
        };
        // A side given no row at all, not even its marker's, is counted on
        // its status line: it vanished unmarked on a short pane (#960).
        // Each line's form is chosen for the room the note leaves: chosen
        // for the whole panel, the note then pushed the hand and cast
        // counts past the clip (#995's review).
        let (opp_hidden, your_hidden) = (Self::board_cut(&opp_bf, limits[0]).1, Self::board_cut(&your_bf, limits[1]).1);
        let opp_stats = Self::status_with_unshown(|room| Self::opponent_stats(view, room), opp_hidden, limits[0], mid_w);
        let your_stats = Self::status_with_unshown(|room| [your_line("  "), your_line(" ")].into_iter()
            .find(|l| str_cols(l) <= room).unwrap_or_else(|| your_line(" ")), your_hidden, limits[1], mid_w);

        // Opponent status line
        let _ = execute!(out, cursor::MoveTo(mid_col, row));
        if is_your_turn {
            let _ = execute!(out, SetForegroundColor(Color::Red));
        } else {
            let _ = execute!(out, SetForegroundColor(Color::Red), SetAttribute(Attribute::Bold));
        }
        let _ = execute!(out, Print(clip_cols(&opp_stats, mid_w)));
        let _ = execute!(out, SetAttribute(Attribute::Reset), ResetColor);
        row += 1;

        // Opponent board
        let bf_content_start = row;
        row = Self::render_battlefield_at(&mut out, &opp_perms, Color::Red, mid_col, row, mid_w, &opp_bf, limits[0], view.you);
        let opp_rows = row - bf_content_start;
        let your_row_count = limits[1].min(your_bf.len());

        // Pad the divider area so the total battlefield is at least 9 lines
        // (opp_status + opp_board + divider + your_board + your_status = content)
        let min_bf_height: u16 = 9;
        let content_rows = 2 + opp_rows + u16::try_from(your_row_count).unwrap_or(u16::MAX); // 2 for status lines
        let padding = if content_rows + 1 < min_bf_height {
            min_bf_height - content_rows
        } else {
            1 // at least 1 line for the divider
        };
        // The padding is the first thing a short pane gives up: rows the
        // block would otherwise paint over hold the hand (#695).
        let natural_end = row as usize + padding as usize + your_row_count + 2
            + hand_rows;
        let padding = if natural_end > block_floor { 1 } else { padding };

        // Draw divider with padding
        let divider_mid = row + padding / 2;
        let dots = "· · ·";
        let dots_pad = mid_w.saturating_sub(dots.chars().count()) / 2;
        let _ = execute!(out, cursor::MoveTo(mid_col + u16::try_from(dots_pad).unwrap_or(u16::MAX), divider_mid),
            SetAttribute(Attribute::Dim), Print(dots), SetAttribute(Attribute::Reset));
        row += padding;

        // Your board
        row = Self::render_battlefield_at(&mut out, &your_perms, Color::Green, mid_col, row, mid_w, &your_bf, limits[1], view.you);

        // Your status line
        let _ = execute!(out, cursor::MoveTo(mid_col, row));
        if is_your_turn {
            let _ = execute!(out, SetForegroundColor(Color::Green), SetAttribute(Attribute::Bold));
        } else {
            let _ = execute!(out, SetForegroundColor(Color::Green));
        }
        let _ = execute!(out, Print(clip_cols(&your_stats, mid_w)));
        let _ = execute!(out, SetAttribute(Attribute::Reset), ResetColor);
        row += 1;

        // Hand separator — starts at mid_col, spans to right edge
        let hand_label = "─── HAND ";
        let hand_line = format!("{}{}", hand_label, "─".repeat(mid_w.saturating_sub(hand_label.chars().count())));
        let _ = execute!(out, cursor::MoveTo(mid_col, row),
            SetAttribute(Attribute::Dim), Print(&hand_line), SetAttribute(Attribute::Reset));
        let _ = execute!(out, cursor::MoveTo(u16::try_from(left_w).unwrap_or(u16::MAX), row),
            SetAttribute(Attribute::Dim), Print("├"), SetAttribute(Attribute::Reset));
        row += 1;

        // Hand, in the rows above the block. A hand that does not fit says
        // how much of it is hidden: at 120x21 the block painted over three
        // of seven cards and nothing on screen said so (#695).
        let (hand_shown, mana_shown) = Self::fit_hand(
            view.your_hand.len(), has_mana, block_floor.saturating_sub(row as usize));
        if view.your_hand.is_empty() {
            Self::mid_print(&mut out, mid_col, &mut row, mid_w, "  (empty)", None, false);
        } else {
            for card in view.your_hand.iter().take(hand_shown) {
                let cost = card.cost.as_ref().map(|c| format!(" {c}")).unwrap_or_default();
                let pt = match (card.power, card.toughness) {
                    (Some(p), Some(t)) => format!(" {p}/{t}"),
                    _ => String::new(),
                };
                if let Some(bg) = Self::basic_land_bg(&card.name) {
                    let _ = execute!(out, cursor::MoveTo(mid_col, row), Print("  "),
                        SetBackgroundColor(bg), SetForegroundColor(Color::Black),
                        Print(&card.name), ResetColor);
                    row += 1;
                } else {
                    Self::mid_print(&mut out, mid_col, &mut row, mid_w,
                        &format!("  {}{}{}", card.name, cost, pt), None, false);
                }
            }
        }

        let hidden = view.your_hand.len().saturating_sub(hand_shown);
        if hidden > 0 {
            Self::mid_print(&mut out, mid_col, &mut row, mid_w,
                &format!("  \u{2026} {hidden} more in hand \u{2014} a larger terminal shows them"),
                None, false);
        }

        // Mana pool at bottom of hand area
        if mana_shown {
            Self::mid_print(&mut out, mid_col, &mut row, mid_w,
                &Self::your_mana_row(&view.your_mana_pool, mid_w), Some(Color::Yellow), false);
        }

        // The prompt block — the separator that carries the notice, the menu,
        // its truncation marker, the hint line and the input row — is the
        // part of the frame the player is typing INTO, so it is the last
        // thing a short pane sacrifices, not the first. It used to be drawn
        // wherever the board happened to end, so below ~24 rows the options,
        // the "… showing" marker and every error notice were pushed off the
        // bottom and the input prompt was painted over the hint line: a
        // prompt with no visible options, no error feedback and no statement
        // that anything was hidden, which is the "indistinguishable from a
        // hung game" symptom #76 exists to prevent (issue #260). Anchor it
        // to the bottom and let the board scroll off above instead.
        row = u16::try_from(Self::prompt_block_row(row as usize, h, min_block))
            .unwrap_or(0);

        // The actions separator. A rule is ONE line: it carries the
        // prompt's label and nothing that has to be read, and the question
        // itself goes on its own rows underneath, where it wraps like any
        // other pane row. A rule that wrapped put the box borders through
        // the middle of the sentence a player was trying to read (#121 is
        // the version of this that only moved the tee).
        if let Some(msg) = message {
            let prefix = "─── ";
            let prefix_len = prefix.chars().count(); // 4
            // Leave room for the prefix + trailing space + at least 1 dash
            let text_w = mid_w.saturating_sub(prefix_len + 2);
            let (title, detail) = Self::rule_title(msg, text_w);
            let label = format!("{prefix}{title} ");
            let full = format!("{}{}", label, "─".repeat(mid_w.saturating_sub(str_cols(&label))));
            let _ = execute!(out, cursor::MoveTo(mid_col, row),
                SetAttribute(Attribute::Dim), Print(&full), SetAttribute(Attribute::Reset));
            let _ = execute!(out, cursor::MoveTo(u16::try_from(left_w).unwrap_or(u16::MAX), row),
                SetAttribute(Attribute::Dim), Print("├"), SetAttribute(Attribute::Reset));
            if has_right {
                let _ = execute!(out, cursor::MoveTo(right_sep_col, row),
                    SetAttribute(Attribute::Dim), Print("┤"), SetAttribute(Attribute::Reset));
            }
            row += 1;
            if let Some(detail) = detail {
                for line in Self::wrap_indented(&format!("  {detail}"), mid_w) {
                    if row as usize >= h { break; }
                    Self::clear_mid_row(&mut out, mid_col, right_sep_col, has_right, row);
                    let _ = execute!(out, cursor::MoveTo(mid_col, row), Print(&line));
                    row += 1;
                }
            }
            for line in notice.map(|n| Self::wrap_indented(&format!("  {n}"), mid_w)).unwrap_or_default() {
                if row as usize >= h { break; }
                Self::clear_mid_row(&mut out, mid_col, right_sep_col, has_right, row);
                let _ = execute!(out, cursor::MoveTo(mid_col, row),
                    SetForegroundColor(Color::Red), Print(&line), ResetColor);
                row += 1;
            }
        } else {
            let action_line = "─".repeat(mid_w);
            let _ = execute!(out, cursor::MoveTo(mid_col, row),
                SetAttribute(Attribute::Dim), Print(&action_line), SetAttribute(Attribute::Reset));
            let _ = execute!(out, cursor::MoveTo(u16::try_from(left_w).unwrap_or(u16::MAX), row),
                SetAttribute(Attribute::Dim), Print("├"), SetAttribute(Attribute::Reset));
            if has_right {
                let _ = execute!(out, cursor::MoveTo(right_sep_col, row),
                    SetAttribute(Attribute::Dim), Print("┤"), SetAttribute(Attribute::Reset));
            }
            row += 1;
        }

        // Action list (only when actions are provided)
        let mut page = MenuPage::default();
        if let Some(labels) = actions {
            // Lines left for the menu once the hint and prompt rows below it
            // are reserved. A menu longer than the pane used to keep printing
            // past the bottom — 11 of 35 mulligan-bottom options were simply
            // invisible (#60) — and the marker #60 added still left hidden
            // entries reachable only by typing a number the player could not
            // see, which mis-cast a spell in a real game (#96). The menu now
            // renders a page starting at `menu_offset`, advanced with 'm';
            // indices are absolute, so any number works from any page.
            // Two rows below the menu are the hint line and the input row.
            // Two kinds of row sit under the menu, and both wrap rather
            // than being cut: the hint line, whose height is known now, and
            // the paging marker, whose height is the same whichever page it
            // ends up describing. Under them is the input row.
            // Folded exactly as `prompt_block_min_rows` measured it, so the
            // block anchored for it is the block drawn (#960).
            let rest = Self::title_rows(message, notice, mid_w)
                + Self::menu_list_reservation(labels, mid_w, h) + 1;
            let hint_lines = Self::menu_hint_lines(labels, has_right, rest, mid_w, h);
            let marker_h = Self::marker_lines(
                labels.len().saturating_sub(1), MENU_PAGE_KEYS, mid_w);
            let avail = h.saturating_sub(row as usize + hint_lines.len() + 1);
            // A row that does not fit the pane wraps under a hanging indent;
            // nothing on it is cut. Every way of clipping a row lost the
            // part of it a real game needed — most recently the third card
            // of a "Bottom A, B, C" row, so 14 of 25 bottoming options
            // printed as 5 identical lines at 100 columns (issue #318). The
            // index column is as wide as the widest index, so the text of
            // every row, and every continuation line, starts in the same
            // column.
            let idx_w = labels.len().saturating_sub(1).to_string().chars().count();
            let plen = 4 + idx_w;
            let rows = Self::wrap_menu_rows(labels, mid_w.saturating_sub(plen));
            let heights: Vec<usize> = rows.iter().map(|r| r.len().max(1)).collect();
            let (offset, shown, paged) = Self::menu_page_lines(&heights, avail, menu_offset, marker_h);
            page = MenuPage { offset, shown, avail, marker_h, heights };
            let indent = " ".repeat(plen);
            'rows: for (i, lines) in rows.iter().enumerate().skip(offset).take(shown) {
                for (k, line) in lines.iter().enumerate() {
                    if row as usize >= h { break 'rows; }
                    Self::clear_mid_row(&mut out, mid_col, right_sep_col, has_right, row);
                    let _ = execute!(out, cursor::MoveTo(mid_col, row));
                    if k == 0 {
                        let _ = execute!(out,
                            SetAttribute(Attribute::Bold), Print(format!("  {i:>idx_w$}")),
                            SetAttribute(Attribute::Reset), Print(": "));
                    } else {
                        let _ = execute!(out, Print(&indent));
                    }
                    Self::print_action_label(&mut out, line);
                    row += 1;
                }
            }
            // The marker is the LAST row sacrificed, not the first: a menu
            // that does not fit has to say so, or the pane reads as a game
            // that has stopped asking (issue #260).
            if paged {
                let marker = Self::page_marker(offset, shown, labels.len() - 1, MENU_PAGE_KEYS);
                for line in Self::wrap_indented(&marker, mid_w) {
                    if row as usize >= h { break; }
                    Self::clear_mid_row(&mut out, mid_col, right_sep_col, has_right, row);
                    let _ = execute!(out, cursor::MoveTo(mid_col, row),
                        SetAttribute(Attribute::Dim), Print(&line),
                        SetAttribute(Attribute::Reset));
                    row += 1;
                }
            }

            // Kept inside the panel like every other row — at full length
            // this ate the right border and the card panel behind it (#53) —
            // but wrapped rather than cut, so the last pane key is still
            // legible at 100 columns (issue #318).
            for line in &hint_lines {
                if row as usize >= h { break; }
                Self::clear_mid_row(&mut out, mid_col, right_sep_col, has_right, row);
                let _ = execute!(out, cursor::MoveTo(mid_col, row),
                    SetAttribute(Attribute::Dim), Print(line),
                    SetAttribute(Attribute::Reset));
                row += 1;
            }
        }

        // ── Right panel: card reference ──
        if has_right {
            let registry = mtg_engine::cards::CardRegistry::with_all_cards();
            let card_refs = Self::build_card_refs(view, &registry, card_filter);
            Self::render_right_panel(&mut out, &card_refs, right_col, right_w, h, card_filter);
        }

        // Print prompt and move cursor to input area in middle panel. The row
        // is cleared first: on a pane too short for the whole frame the menu
        // block is anchored to the bottom and drawn OVER the board, so the
        // prompt row can still hold whatever the board wrote there — the
        // reported 16-row pane showed "  > om Blade {1}{B}res {W}2"
        // (issue #260).
        Self::clear_mid_row(&mut out, mid_col, right_sep_col, has_right, row);
        let _ = execute!(out, cursor::MoveTo(mid_col, row), Print("  > "));
        let _ = out.flush();
        page
    }


    /// Display name for a counter kind, as it reads on a battlefield line.
    fn counter_display_name(ct: mtg_engine::types::CounterType) -> &'static str {
        ct.label()
    }

    /// " {2 hatchling, 3 +1/+1}" for a permanent's non-loyalty counters, or
    /// "" when it has none. Counters are public information (CR 122.3) and
    /// were invisible everywhere in the CLI except the log line that added
    /// them (issue #82); loyalty stays with the planeswalker line's own
    /// `[N loyalty]` rendering (#58).
    /// Join a battlefield row's three parts, shortening the elastic middle
    /// rather than the tail when the row does not fit.
    ///
    /// `head` (name, P/T, counters) and `tail` (tap / sickness / damage
    /// flags) are what the row is read for; the attachment and keyword list
    /// in between is the part that grows without bound. Truncating the whole
    /// string dropped the tail first.
    /// `budget` is the room the row actually has, in columns, and the
    /// result never exceeds it. This used to subtract a flat 4 for an `Nx `
    /// prefix a caller pasted on afterwards — one column short of the
    /// `"  " + "2x "` the caller really added, so every collapsed row came
    /// out at `max_w + 1` and the print site hard-clipped it back, through
    /// the flags and with no `…` to say so (#508). The prefix is the
    /// caller's to measure and take off the budget.
    ///
    /// When even `head` and `tail` together do not fit, the head is what
    /// gives way: the tail is the row's live state (#270), and a row that
    /// simply overran the pane wrapped into the next pane's column (#507).
    fn elide_middle(head: &str, elastic: &str, tail: &str, budget: usize) -> String {
        let fixed = str_cols(head) + str_cols(tail);
        if fixed + str_cols(elastic) <= budget {
            return format!("{head}{elastic}{tail}");
        }
        let long_tail = str_cols(tail) * 2 > budget;
        if fixed <= budget {
            // The middle is cut, and a bracket it opened is closed: the cut
            // used to land anywhere, so "[equip Demonmail Hauberk]" read
            // "[e…" with the tail's own "[" straight after it (#781). When
            // there is no room left for any of it beside a long tail, the
            // two share instead, below.
            let mid = Self::clip_closed(elastic, budget - fixed);
            if !mid.is_empty() || !long_tail {
                return format!("{head}{mid}{tail}");
            }
        }
        // Head and tail together do not fit — a long restriction in the tail
        // ("[doesn't untap during its controller's untap step]") did this at
        // 140 columns. The head is what the row IS (name, P/T), so it stays
        // whole while there is room for a useful share of the rest, and the
        // tail and the middle split what is left, each cut from its end with
        // its brackets closed. The tail's leading flags ([T], [S]) are what
        // survive of it; the middle's first entry is what survives of it, so
        // an attached Equipment is not dropped off the pane (#781).
        // Only when there IS a middle to lose and the tail is itself most of
        // the row: a short tail is the row's identity or live state — a
        // Curse's "[enchanting opponent]" (#507), "[can't block this turn]"
        // (#510) — and an enchantment's long one ("[names: Brimstone
        // Volley]") has no middle beside it; both keep priority over the
        // name below.
        let rest = budget.saturating_sub(str_cols(head));
        if !elastic.is_empty() && rest >= Self::MIN_SHARE && long_tail {
            let tail_room = str_cols(tail).min((rest / 2).max(Self::MIN_SHARE));
            let tail_cut = Self::clip_closed(tail, tail_room);
            let mid = Self::clip_closed(elastic, rest - str_cols(&tail_cut));
            let mid = if mid.is_empty() && str_cols(&tail_cut) + 2 <= rest {
                " …".to_string()
            } else {
                mid
            };
            return format!("{head}{mid}{tail_cut}");
        }
        let head_room = budget.saturating_sub(str_cols(tail));
        if head_room > 1 {
            // Closed like the rest: the head can carry "(#45)" or a
            // counters "{2 +1/+1}" (#781's review).
            let cut = Self::clip_closed(head, head_room);
            if !cut.is_empty() {
                return format!("{cut}{tail}");
            }
        }
        // The tail alone is wider than the row. It is still cut, but it
        // says so, and a bracket it opened is closed: "Galvanic Juggernaut
        // 5/5 [attacks each combat if able, doesn't" read as a whole row
        // that happened to end mid-phrase (#702).
        let joined = format!("{head}{tail}");
        let cut = Self::clip_closed(&joined, budget);
        if cut.is_empty() { clip_cols(&joined, budget) } else { cut }
    }

    /// The middle pane's header, as its two runs: the status cut with a
    /// "…" and its parenthesis closed, and the pass-mode label whole or not
    /// at all. A plain clip printed "(you are p1, on th" and "[AUTO-P"
    /// (#781's review).
    fn header_runs(status: &str, label: &str, width: usize) -> [String; 2] {
        let status = Self::clip_closed(status, width);
        let room = width.saturating_sub(str_cols(&status));
        let label = if str_cols(label) <= room { label.to_string() } else { String::new() };
        [status, label]
    }

    /// A yes/no question in `room` columns, keeping its "(y/n)> " hint: a
    /// plain clip cut the hint first, so at 50 columns the concede question
    /// read "Are you sure you want to concede? (…)" and never said which
    /// keys answer it (#963). The question is what is cut instead.
    fn fit_yn_question(prompt: &str, room: usize) -> String {
        const HINT: &str = " (y/n)> ";
        if str_cols(prompt) <= room {
            return prompt.to_string();
        }
        let Some(question) = prompt.strip_suffix(HINT) else {
            return Self::clip_closed_or_cut(prompt, room);
        };
        let head = Self::clip_closed(question, room.saturating_sub(str_cols(HINT)));
        if head.trim().is_empty() {
            return Self::clip_closed_or_cut(prompt.trim_start(), room);
        }
        format!("{head}{HINT}")
    }

    /// `clip_closed`, or a plain cut when not even "x…" fits.
    fn clip_closed_or_cut(s: &str, room: usize) -> String {
        let cut = Self::clip_closed(s, room);
        if cut.is_empty() { clip_cols(s, room) } else { cut }
    }

    /// The least room a region is given before `elide_middle` falls back to
    /// cutting the head: enough for "[T] [S]" or a word and its "…]".
    const MIN_SHARE: usize = 12;

    /// `s` in at most `room` columns: whole if it fits, else cut from its
    /// end with "…" and every bracket or parenthesis it opened closed after
    /// it (a brace is cut back to before it) — or "" when not even that
    /// fits.
    fn clip_closed(s: &str, room: usize) -> String {
        if str_cols(s) <= room {
            return s.to_string();
        }
        let closers = |t: &str| -> String {
            let mut open: Vec<char> = Vec::new();
            for ch in t.chars() {
                match ch {
                    '[' => open.push(']'),
                    '(' => open.push(')'),
                    '{' => open.push('}'),
                    ']' | ')' | '}' if open.last() == Some(&ch) => { open.pop(); }
                    _ => {}
                }
            }
            open.iter().rev().collect()
        };
        for keep in (1..room).rev() {
            let kept = clip_cols(s, keep);
            let kept = kept.trim_end();
            if kept.trim().is_empty() {
                break;
            }
            let close = closers(kept);
            // A brace is a mana symbol or a counters list: "{B…}" is
            // neither, so the cut goes back to before it instead.
            if close.contains('}') {
                continue;
            }
            if str_cols(kept) + 1 + close.chars().count() <= room {
                return format!("{kept}…{close}");
            }
        }
        String::new()
    }

    /// Group identical rows into one `(count, row)` entry, first-appearance
    /// order, as the lands summary already does: an Endless Ranks of the
    /// Dead board grew one row per token and pushed the hand, the action
    /// list and the prompt clean off the pane (issue #74).
    ///
    /// Rows are grouped on their *unelided* parts. Grouping on the finished
    /// string merges two permanents that differ only where elision cut, and
    /// the pane then claims they are identical (#508).
    fn collapse_rows<T: PartialEq>(rows: Vec<T>) -> Vec<(usize, T)> {
        let mut counted: Vec<(usize, T)> = Vec::new();
        for r in rows {
            match counted.iter_mut().find(|(_, l)| *l == r) {
                Some((n, _)) => *n += 1,
                None => counted.push((1, r)),
            }
        }
        counted
    }

    /// What kind of object this is, as opposed to what state it is in:
    /// `[tok]` for a token, `[copy]` for a permanent that is a copy of
    /// something else. One helper, read by the battlefield row and by the
    /// `i` list, because these are the marks that tell two permanents with
    /// the same name and the same P/T apart — and the `i` list, which is the
    /// screen you type a number into to reach a detail page, had neither of
    /// them (issues #556, #557).
    ///
    /// CR 111.4 leaves the word "Token" out of a token's name, so the pane
    /// says it here instead; otherwise a Spirit token and a card named
    /// Spirit render identically and the CARDS pane, which excludes tokens,
    /// is the only thing that tells them apart (issues #331, #334).
    ///
    /// CR 707.2: a copy is a different permanent from what it copied, and
    /// the difference decides play — an Evil Twin clone has an ability the
    /// original does not and can never transform (CR 701.27d). Unmarked, the
    /// clone's row was byte-identical to the original's and `collapse_rows`
    /// counted the two as `2x`, which is not a thin row but a false one
    /// (#557, and #508 for why this pane must not group what differs).
    /// `[tok]` implies it, so a token copy is not also told it is a copy.
    fn identity_marks(perm: &PermanentView) -> String {
        if perm.is_token {
            " [tok]".to_string()
        } else if perm.is_copy {
            " [copy]".to_string()
        } else {
            String::new()
        }
    }

    /// Whose card a permanent is, when that is not the player controlling
    /// it: `[owned by opp]` on a creature you took, `[owned by you]` on one
    /// the opponent took. Empty otherwise.
    ///
    /// The owner is what a control effect ending gives it back to (CR
    /// 611.2b) and whose graveyard it goes to (CR 404.1), and no row said
    /// it: the stolen Vampire Interloper stood on its own row only by its id
    /// (#740), and a stolen land, artifact or enchantment still merged into
    /// its controller's own copies. One helper, read by every battlefield
    /// row, the lands line and the `i` list, so none of them can drop it.
    fn owner_mark(perm: &PermanentView, view_you: mtg_engine::ids::PlayerId) -> &'static str {
        if perm.owner == perm.controller {
            ""
        } else if perm.owner == view_you {
            " [owned by you]"
        } else {
            " [owned by opp]"
        }
    }

    fn counters_suffix(counters: &HashMap<mtg_engine::types::CounterType, u32>) -> String {
        let mut parts: Vec<String> = counters.iter()
            .filter(|&(ct, n)| *ct != mtg_engine::types::CounterType::Loyalty && *n > 0)
            .map(|(ct, n)| format!("{n} {}", Self::counter_display_name(*ct)))
            .collect();
        if parts.is_empty() {
            return String::new();
        }
        parts.sort();
        format!(" {{{}}}", parts.join(", "))
    }

    /// One side's rows of the battlefield pane, in the order they are drawn.
    /// Built before anything is printed, so a side can be measured and cut
    /// to the rows the frame has for it (#774).
    #[allow(clippy::too_many_arguments)]
    fn battlefield_rows(perms: &[&PermanentView], color: Color, max_w: usize,
                        all_perms: &[PermanentView], lands_last: bool,
                        view_you: mtg_engine::ids::PlayerId) -> Vec<BfRow> {
        let has_type = |p: &&PermanentView, t: CardType| p.card_types.contains(&t);
        let lands = perms.iter().filter(|p| has_type(p, CardType::Land)).count();
        let creatures: Vec<_> = perms.iter().filter(|p| has_type(p, CardType::Creature)).collect();
        let enchantments: Vec<_> = perms.iter().filter(|p|
            has_type(p, CardType::Enchantment) && !has_type(p, CardType::Creature)).collect();
        let artifacts: Vec<_> = perms.iter().filter(|p|
            has_type(p, CardType::Artifact) && !has_type(p, CardType::Creature) && !has_type(p, CardType::Land)).collect();
        // Planeswalkers get their own bucket — any permanent type outside the
        // buckets above simply vanished from the panel, and loyalty (their
        // defining public state, CR 306.5b) was shown nowhere (#58).
        let planeswalkers: Vec<_> = perms.iter().filter(|p|
            has_type(p, CardType::Planeswalker) && !has_type(p, CardType::Creature)).collect();

        // The attachment bracket for each creature, built from ALL permanents
        // (auras can be controlled by a different player than the creature
        // they're attached to, e.g. Pacifism). Equipment counts too: a
        // creature's line shows everything on it, aura or Pike — filtering to
        // enchantments left Equipment invisible outside the inspector
        // (issue #83, CR 301.5c).
        let mut aura_map: HashMap<ObjectId, String> = HashMap::new();
        for host in all_perms.iter().filter_map(|p| p.attached_to) {
            aura_map.entry(host).or_insert_with(||
                Self::attachment_marks(host, all_perms, view_you));
        }

        let mut rows: Vec<BfRow> = Vec::new();
        // A creature row stands for its creatures and for what is attached
        // to them, which has no row of its own: when the row is cut, "… N
        // more" counts the Equipment and Auras that went with it (#781's
        // review). Rows group only identical attachment marks, so every
        // member carries as many as the first.
        for (n, parts, first) in Self::creature_groups(&creatures, &aura_map, view_you) {
            let attached = all_perms.iter().filter(|p| p.attached_to == Some(first)).count();
            rows.push(BfRow::Line(Some(color), Self::counted_row(n, &parts, max_w), n * (1 + attached)));
        }
        let enchantment_parts: Vec<_> = enchantments.iter()
            .filter(|e| e.attached_to.is_none())
            .map(|e| Self::enchantment_row_parts(e, view_you))
            .collect();
        for (n, parts) in Self::collapse_rows(enchantment_parts) {
            rows.push(BfRow::Line(Some(Color::Magenta), Self::counted_row(n, &parts, max_w), n));
        }
        // Attached Equipment rides on its creature's line (above), like
        // attached auras — not in the standalone artifact list.
        let artifact_parts: Vec<_> = artifacts.iter()
            .filter(|a| a.attached_to.is_none())
            .map(|a| Self::artifact_row_parts(a, view_you))
            .collect();
        for (n, parts) in Self::collapse_rows(artifact_parts) {
            rows.push(BfRow::Line(None, Self::counted_row(n, &parts, max_w), n));
        }
        for pw in &planeswalkers {
            rows.push(BfRow::Line(Some(Color::Cyan),
                Self::counted_row(1, &Self::planeswalker_row_parts(pw, view_you), max_w), 1));
        }
        if lands > 0 {
            if lands_last {
                rows.push(BfRow::Lands(lands));
            } else {
                rows.insert(0, BfRow::Lands(lands));
            }
        }
        rows
    }

    /// Which of a side's rows fit in `limit` rows, in drawing order: `Some(i)`
    /// is row `i`, `None` is the "… N more" marker standing in for the rest,
    /// with N (the permanents it stands for) returned beside the plan.
    ///
    /// A side taller than its share used to be printed whole and painted
    /// over by the prompt block, so the rows lost were the bottom of the
    /// board — the player's own creatures, lands, life and hand — with
    /// nothing saying they existed (#774). The lands summary is one row
    /// that stands for a whole mana base, so it is the last row a side
    /// gives up; the marker takes the place of the rows it replaces.
    fn board_cut(rows: &[BfRow], limit: usize) -> (Vec<Option<usize>>, usize) {
        if rows.len() <= limit {
            return ((0..rows.len()).map(Some).collect(), 0);
        }
        let perms = |r: &BfRow| match r { BfRow::Lands(n) | BfRow::Line(_, _, n) => *n };
        if limit <= 1 {
            let plan = if limit == 1 { vec![None] } else { Vec::new() };
            return (plan, rows.iter().map(perms).sum());
        }
        let lands_at = rows.iter().position(|r| matches!(r, BfRow::Lands(_)));
        let mut room = limit - 1 - usize::from(lands_at.is_some());
        let mut plan = Vec::new();
        let mut hidden = 0;
        for (i, r) in rows.iter().enumerate() {
            if Some(i) == lands_at { continue; }
            if room > 0 {
                plan.push(Some(i));
                room -= 1;
            } else {
                hidden += perms(r);
            }
        }
        plan.push(None);
        match lands_at {
            Some(0) => plan.insert(0, Some(0)),
            Some(i) => plan.push(Some(i)),
            None => {}
        }
        (plan, hidden)
    }

    /// Split `budget` rows between sections that each want `demands[i]`:
    /// the smallest wants are met in full and what is left is shared
    /// evenly among the rest, so one tall side cannot take every row from
    /// the other side and the hand (#774).
    ///
    /// First, every section that wants anything gets one row, in the order
    /// given, while the budget lasts: one row is a side's "… N more
    /// permanents" marker. Shared evenly, a short pane gave a side none,
    /// and the opponent's whole board vanished with nothing saying it was
    /// there (#960).
    fn share_rows(demands: &[usize], budget: usize) -> Vec<usize> {
        let mut give = vec![0; demands.len()];
        let mut left = budget;
        for (g, &d) in give.iter_mut().zip(demands) {
            if d > 0 && left > 0 {
                *g = 1;
                left -= 1;
            }
        }
        let mut order: Vec<usize> = (0..demands.len()).collect();
        order.sort_by_key(|&i| demands[i] - give[i]);
        for (k, &i) in order.iter().enumerate() {
            let fair = left / (demands.len() - k);
            let more = (demands[i] - give[i]).min(fair);
            give[i] += more;
            left -= more;
        }
        give
    }

    /// One side's lands as the lands line counts them: by name, in the order
    /// each name first appears, untapped and tapped — and a land another
    /// player owns apart from its controller's own, with its `owner_mark`.
    /// Grouped by name alone, a stolen Forest was one of "3x Forest" and
    /// nothing said whose it was (#740).
    fn land_groups<'a>(lands: &[&'a PermanentView], view_you: mtg_engine::ids::PlayerId)
        -> Vec<(&'a str, &'static str, usize, usize)>
    {
        let mut groups: Vec<(&'a str, &'static str, usize, usize)> = Vec::new();
        for land in lands {
            let owner = Self::owner_mark(land, view_you);
            let entry = match groups.iter_mut().find(|(n, o, _, _)| *n == land.name && *o == owner) {
                Some(entry) => entry,
                None => {
                    groups.push((land.name.as_str(), owner, 0, 0));
                    groups.last_mut().expect("just pushed")
                }
            };
            if land.tapped { entry.3 += 1; } else { entry.2 += 1; }
        }
        groups
    }

    /// Draw one side of the battlefield from `row`, at most `limit` rows of
    /// it, and return the next row.
    #[allow(clippy::too_many_arguments)]
    fn render_battlefield_at(out: &mut io::Stdout, perms: &[&PermanentView], color: Color,
                              col: u16, mut row: u16, max_w: usize, rows: &[BfRow],
                              limit: usize, view_you: mtg_engine::ids::PlayerId) -> u16 {
        let lands: Vec<&PermanentView> = perms.iter().copied()
            .filter(|p| p.card_types.contains(&CardType::Land)).collect();
        let render_lands = |out: &mut io::Stdout, row: &mut u16| {
            if !lands.is_empty() {
                let summary = Self::land_groups(&lands, view_you);
                let _ = execute!(out, cursor::MoveTo(col, *row),
                    SetForegroundColor(color), Print("  Lands: "), ResetColor);
                // Every other row in this panel is clipped to `max_w`; this
                // one was printed at full length and wrote straight over the
                // CARDS column, wrapping and displacing the whole frame once
                // a real nonbasic mana base was on the battlefield (issue
                // #244). The entries are coloured individually, so the budget
                // is spent entry by entry rather than clipping one string.
                // Whose they are, when not their controller's, after the
                // tapped count (#740).
                let suffix_of = |untapped: usize, tapped: usize, owner: &str| if tapped > 0 && untapped > 0 {
                    format!(" ({tapped} tapped){owner}")
                } else if tapped > 0 {
                    format!(" (tapped){owner}")
                } else {
                    owner.to_string()
                };
                let entry_lens: Vec<usize> = summary.iter().enumerate()
                    .map(|(i, (name, owner, untapped, tapped))| {
                        let sep = if i > 0 { 2 } else { 0 };
                        sep + format!("{}x ", untapped + tapped).chars().count()
                            + name.chars().count()
                            + suffix_of(*untapped, *tapped, owner).chars().count()
                    })
                    .collect();
                let shown = Self::lands_that_fit("  Lands: ".chars().count(), &entry_lens, max_w);
                for (i, (name, owner, untapped, tapped)) in summary.iter().enumerate() {
                    let total = untapped + tapped;
                    let suffix = suffix_of(*untapped, *tapped, owner);
                    if i == shown {
                        let sep = if i > 0 { ", " } else { "" };
                        let more = format!("{sep}+{} more", summary.len() - i);
                        // Past the first entry the marker is known to fit;
                        // a pane too narrow for even "+N more" gets none.
                        if i > 0 || "  Lands: ".chars().count() + more.chars().count() <= max_w {
                            let _ = execute!(out, SetForegroundColor(color), Print(more), ResetColor);
                        }
                        break;
                    }
                    if i > 0 {
                        let _ = execute!(out, SetForegroundColor(color), Print(", "), ResetColor);
                    }
                    let _ = execute!(out, SetForegroundColor(color), Print(format!("{total}x ")), ResetColor);
                    if let Some(bg) = CliPlayer::basic_land_bg(name) {
                        let _ = execute!(out, SetBackgroundColor(bg), SetForegroundColor(Color::Black),
                            Print(name), ResetColor);
                    } else {
                        let _ = execute!(out, SetForegroundColor(color), Print(name), ResetColor);
                    }
                    if !suffix.is_empty() {
                        let _ = execute!(out, SetForegroundColor(color), Print(suffix), ResetColor);
                    }
                }
                *row += 1;
            }
        };

        let (plan, hidden) = Self::board_cut(rows, limit);
        for entry in plan {
            match entry.map(|i| &rows[i]) {
                Some(BfRow::Lands(_)) => render_lands(out, &mut row),
                Some(BfRow::Line(c, text, _)) => {
                    let _ = execute!(out, cursor::MoveTo(col, row));
                    if let Some(c) = c {
                        let _ = execute!(out, SetForegroundColor(*c));
                    }
                    let _ = execute!(out, Print(text), ResetColor);
                    row += 1;
                }
                None => {
                    let marker = clip_cols(&Self::board_more_marker(hidden), max_w);
                    let _ = execute!(out, cursor::MoveTo(col, row), SetForegroundColor(color),
                        SetAttribute(Attribute::Dim), Print(marker),
                        SetAttribute(Attribute::Reset), ResetColor);
                    row += 1;
                }
            }
        }
        row
    }

    /// A side's status line, with how many of its permanents are not on
    /// screen when the pane gave the side no row (`limit` 0), so not even
    /// its "… N more" marker. The count goes ahead of the stats a pane
    /// clips first, after the side's name.
    fn with_unshown(stats: &str, hidden: usize, limit: usize) -> String {
        if limit > 0 || hidden == 0 {
            return stats.to_string();
        }
        let noun = if hidden == 1 { "permanent" } else { "permanents" };
        match stats.split_once(": ") {
            Some((who, rest)) => format!("{who} (+{hidden} {noun} unshown): {rest}"),
            None => format!("{stats}  (+{hidden} {noun} unshown)"),
        }
    }

    /// A status line with [`Self::with_unshown`]'s note, its form chosen by
    /// `line(room)` for the room the note leaves in `width`. Chosen for the
    /// whole panel, the note then pushed the hand and cast counts past the
    /// clip (#995's review). Where the note's words leave too little room
    /// it is "(+N unshown)", which still counts them.
    fn status_with_unshown(line: impl Fn(usize) -> String, hidden: usize, limit: usize, width: usize) -> String {
        let long = |stats: &str| Self::with_unshown(stats, hidden, limit);
        let short = |stats: &str| if limit > 0 || hidden == 0 { stats.to_string() } else {
            match stats.split_once(": ") {
                Some((who, rest)) => format!("{who} (+{hidden} unshown): {rest}"),
                None => format!("{stats}  (+{hidden} unshown)"),
            }
        };
        let mut last = String::new();
        for note in [&long as &dyn Fn(&str) -> String, &short] {
            let room = width.saturating_sub(str_cols(&note("a: b")) - str_cols("a: b"));
            last = note(&line(room));
            if str_cols(&last) <= width {
                return last;
            }
        }
        last
    }

    /// The row that stands in for the part of a side the pane cannot hold.
    fn board_more_marker(hidden: usize) -> String {
        let noun = if hidden == 1 { "permanent" } else { "permanents" };
        format!("  \u{2026} {hidden} more {noun} \u{2014} i to inspect them")
    }

    // (Old render_battlefield removed — replaced by render_battlefield_at)

    /// One creature's battlefield row, in the three regions `elide_middle`
    /// treats differently: `(head, elastic, flags)`. Pure, so the row is
    /// testable without a terminal.
    ///
    /// `auras` are the names of everything attached to it.
    /// What a creature's row says about the permanents attached to it: which
    /// they are, and whose they are when that is not the host's answer.
    ///
    /// The bracket used to be the bare names, comma-joined
    /// (`[Spectral Flight,Silver-Inlaid Dagger]`), which drops two facts that
    /// are public information and decide play. An Aura falls to its OWNER's
    /// graveyard (CR 704.5m) while an Equipment merely unattaches and stays
    /// with ITS controller (CR 704.5n, 301.5c); Curiosity's draw is the Aura
    /// controller's; and every non-removal "enchant creature" Aura in the set
    /// is castable on either side of the table, so the bracket was genuinely
    /// ambiguous rather than inferable from the name. The `i` screen had both
    /// facts all along and the pane dropped them (issue #503).
    ///
    /// The controller is marked only when it differs from the host's — the
    /// case the row cannot otherwise convey, and the one that is actively
    /// misleading: CR 301.5d keeps an Equipment attached across a control
    /// change, so a stolen creature carries its former controller's Equipment
    /// into the thief's half of the pane. Where they agree, the half of the
    /// pane the row is printed in has already said it.
    ///
    /// Aura and Equipment are split the way the `i` screen splits them
    /// (#83), in the pane's own terser vocabulary — `aura` and `equip`
    /// rather than the `i` screen's full "Enchanted by:" / "Equipped with:",
    /// and repeats collapsed to `Nx` the way the lands line already does.
    /// Both because the pane is at its width budget: spelled out in full, a
    /// creature under two Auras and an Equipment elided the Equipment off
    /// the row entirely, which trades one missing fact for another. The
    /// whole thing lands in the row's elastic part, so `elide_middle` takes
    /// it before the flags either way.
    fn attachment_marks(
        host: ObjectId,
        all_perms: &[PermanentView],
        view_you: mtg_engine::ids::PlayerId,
    ) -> String {
        let host_controller = all_perms.iter()
            .find(|p| p.object_id == host)
            .map(|p| p.controller);
        let label = |p: &PermanentView| -> String {
            if host_controller == Some(p.controller) {
                p.name.clone()
            } else if p.controller == view_you {
                format!("{} (yours)", p.name)
            } else {
                format!("{} (opp)", p.name)
            }
        };
        let (auras, equipment): (Vec<&PermanentView>, Vec<&PermanentView>) = all_perms.iter()
            .filter(|p| p.attached_to == Some(host))
            .partition(|p| p.card_types.contains(&CardType::Enchantment));
        // Two of a kind on one creature is one entry with a count, as the
        // lands line does it: "Spectral Flight (opp), Spectral Flight (opp)"
        // spends thirty characters saying one thing twice.
        let collapse = |ps: Vec<&PermanentView>| -> Vec<String> {
            let mut out: Vec<(String, usize)> = Vec::new();
            for p in ps {
                let name = label(p);
                match out.iter_mut().find(|(n, _)| *n == name) {
                    Some(entry) => entry.1 += 1,
                    None => out.push((name, 1)),
                }
            }
            out.into_iter()
                .map(|(n, c)| if c == 1 { n } else { format!("{c}x {n}") })
                .collect()
        };
        let mut out = String::new();
        if !auras.is_empty() {
            out.push_str(&format!(" [aura {}]", collapse(auras).join(", ")));
        }
        if !equipment.is_empty() {
            out.push_str(&format!(" [equip {}]", collapse(equipment).join(", ")));
        }
        out
    }

    /// One battlefield row: indented, counted when it stands for several
    /// identical permanents, and fitted to what is left of the pane once
    /// that indent and `Nx ` prefix have been paid for.
    ///
    /// Every row kind goes through this. They used to fit themselves in
    /// four different places and two of them did not fit at all, which is
    /// how a single Curse of the Pierced Heart came to be printed across
    /// the STACK pane (#507); and the prefix was applied *after* the fit,
    /// against a budget that guessed it at four columns rather than the
    /// five or six it costs, so a collapsed row overran and was clipped
    /// back through its own flags (#508).
    fn counted_row(n: usize, parts: &(String, String, String), max_w: usize) -> String {
        let prefix = if n > 1 { format!("  {n}x ") } else { "  ".to_string() };
        let budget = max_w.saturating_sub(str_cols(&prefix));
        format!("{prefix}{}", Self::elide_middle(&parts.0, &parts.1, &parts.2, budget))
    }

    /// One standalone enchantment's battlefield row, in `elide_middle`'s
    /// three regions.
    ///
    /// Whom a Curse enchants (CR 702.5d, issue #81) and the card a Nevermore
    /// names (issue #130) are the whole of such a permanent's identity — two
    /// Curses are otherwise the same row — so they ride in the protected
    /// tail and the name is what gives way when the row does not fit. The
    /// row used to be printed at its natural length with no budget at all,
    /// and one Curse of the Pierced Heart at 60 columns wrapped into the
    /// STACK pane's column (#507).
    fn enchantment_row_parts(e: &PermanentView, view_you: mtg_engine::ids::PlayerId)
        -> (String, String, String)
    {
        let host = match e.attached_to_player {
            Some(p) if p == view_you => " [enchanting you]".to_string(),
            Some(_) => " [enchanting opponent]".to_string(),
            None => String::new(),
        };
        let named = e.named_card.as_ref()
            .map(|n| format!(" [names: {n}]"))
            .unwrap_or_default();
        (format!("{}{}", e.name, Self::legend_mark(e)),
         String::new(),
         format!("{}{host}{named}{}", Self::owner_mark(e, view_you), CliPlayer::counters_suffix(&e.counters)))
    }

    /// One standalone artifact's battlefield row, split like the others.
    /// `[T]` is live state and stays in the tail; the name gives way (#507).
    fn artifact_row_parts(a: &PermanentView, view_you: mtg_engine::ids::PlayerId) -> (String, String, String) {
        (format!("{}{}", a.name, Self::legend_mark(a)),
         String::new(),
         format!("{}{}{}", Self::owner_mark(a, view_you), CliPlayer::counters_suffix(&a.counters),
             if a.tapped { " [T]" } else { "" }))
    }

    /// One planeswalker's battlefield row. Loyalty is its defining public
    /// state (CR 306.5b, issue #58), so it is in the tail.
    fn planeswalker_row_parts(pw: &PermanentView, view_you: mtg_engine::ids::PlayerId) -> (String, String, String) {
        let loyalty = pw.counters.get(&mtg_engine::types::CounterType::Loyalty)
            .copied().unwrap_or(0);
        let dmg = if pw.damage_marked > 0 { format!(" ({}d)", pw.damage_marked) } else { String::new() };
        (format!("{}{}", pw.name, Self::legend_mark(pw)),
         String::new(),
         format!("{} [{loyalty} loyalty]{dmg}", Self::owner_mark(pw, view_you)))
    }

    fn creature_row_parts(c: &PermanentView, auras: Option<&String>) -> (String, String, String) {
        let pt = match (c.effective_power, c.effective_toughness) {
            (Some(p), Some(t)) => format!(" {p}/{t}"),
            _ => match (c.power, c.toughness) {
                (Some(p), Some(t)) => format!(" {p}/{t}"),
                _ => String::new(),
            },
        };
        let auras = auras.map_or_else(String::new, |marks| marks.clone());
        let dmg = if c.damage_marked > 0 { format!(" ({}d)", c.damage_marked) } else { String::new() };
        // A hasty creature isn't slowed by summoning sickness —
        // '[S]' read as "cannot attack" on a creature whose attack
        // was perfectly legal (issue #139).
        let sick = c.affected_by_summoning_sickness;
        // CR 508.1k/509.1g: attacking and blocking are public state,
        // and `[T]` — the same mark a creature gets for tapping for
        // mana — was the only thing the pane said about either
        // (issue #245).
        let combat = if c.attacking.is_some() && c.blocked && c.blocked_by.is_empty() {
            // Blocked, by creatures that have all left combat: it deals
            // no combat damage unless it has trample (CR 509.1h, 506.4),
            // and a bare `[ATK]` read as an unblocked attacker (#725).
            " [ATK, blocked]"
        } else if c.attacking.is_some() {
            " [ATK]"
        } else if !c.blocking.is_empty() || c.is_blocking {
            // Still a blocking creature with its attacker gone (CR
            // 510.1d): it stays in combat to the end of combat (#983).
            " [BLK]"
        } else {
            ""
        };
        // CR 111.4 leaves the word "Token" out of a token's name, so
        // the pane says it here instead — otherwise a Spirit token and
        // a card named Spirit render identically, and the CARDS pane
        // (which excludes tokens) is the only thing that tells them
        // apart (issues #331, #334).
        // A live regeneration shield (CR 701.19a) is public information and
        // it decides whether removal is worth casting and whether a block
        // trades. The row carried every other mark and not this one, so the
        // only trace of a shield was the line that spent it (issue #468).
        // A second shield stacks, so the count is meaningful.
        let regen = Self::regen_marker(c);
        // What the permanent may not do this turn (#504) is in the tail
        // with the other combat-decisive marks, not in the ability list.
        // Appended there it sat behind "legendary", every keyword and every
        // protection, so it was the FIRST thing elision took — on an Elite
        // Inquisitor it was gone at 200 columns, while the LLM seat, which
        // has no width budget at all, was told it on every call (#510).
        // It is volatile, it is on no card, and it decides whether the
        // block the player is about to declare is even legal: that is the
        // same argument #270 made for the tap and sickness flags.
        let restrictions = if c.restrictions.is_empty() {
            String::new()
        } else {
            format!(" [{}]", c.restrictions.join(", "))
        };
        let flags = format!("{}{}{}{}{}{}{}",
            Self::identity_marks(c),
            if c.tapped { " [T]" } else { "" },
            if sick { " [S]" } else { "" },
            regen,
            combat,
            dmg,
            restrictions);
        // The permanent's live keywords and protections. A flying
        // token rendered exactly like a ground creature, and a
        // creature that had lost defender still read "Defender" from
        // its printed card — the block decision is made off this line
        // (issue #243). "legendary" leads the list: it is the supertype
        // that arms the legend rule (CR 704.5j), and nothing on the board
        // said it until the prompt that took one of two legends away
        // (issue #333).
        let mut abilities: Vec<String> = Vec::new();
        if Self::is_legendary(c) {
            abilities.push("legendary".into());
        }
        abilities.extend(c.keywords.iter().map(|k| k.label().to_string()));
        abilities.extend(c.protections.iter().cloned());
        let kw = if abilities.is_empty() {
            String::new()
        } else {
            format!(" ({})", abilities.join(", "))
        };
        // head is what must survive, elastic is what may be elided:
        // the flags used to be last and were the first thing a long
        // attachment list pushed off the end, so a tapped, damaged,
        // summoning-sick voltron creature read as a clean untapped
        // one (issue #270).
        (format!("{}{}{}", c.name, pt, CliPlayer::counters_suffix(&c.counters)),
         format!("{auras}{kw}"),
         flags)
    }

    /// The creature rows of one side of the battlefield, identical ones
    /// collapsed to `Nx`.
    ///
    /// A row that shares its name with another row it is *not* collapsed
    /// with carries the creature's id, the way the menu does: since #612
    /// a menu row tells two Grizzly Bears apart only by `(#45)`, and the
    /// pane printed both as plain "Grizzly Bears 2/2", so which one wore the
    /// Torch could not be read off the main screen (issue #634). Rows that
    /// collapse are interchangeable and stay id-free; a name nothing else
    /// shares needs no id to be matched.
    #[cfg(test)]
    fn creature_rows(creatures: &[&&PermanentView], aura_map: &HashMap<ObjectId, String>,
                     view_you: mtg_engine::ids::PlayerId)
        -> Vec<(usize, (String, String, String))>
    {
        Self::creature_groups(creatures, aura_map, view_you).into_iter().map(|(n, parts, _)| (n, parts)).collect()
    }

    /// `creature_rows`, with the first creature each row stands for.
    fn creature_groups(creatures: &[&&PermanentView], aura_map: &HashMap<ObjectId, String>,
                       view_you: mtg_engine::ids::PlayerId)
        -> Vec<(usize, (String, String, String), ObjectId)>
    {
        // Whose card it is leads the protected flags (#740).
        let parts: Vec<_> = creatures.iter()
            .map(|c| {
                let (head, mid, flags) = Self::creature_row_parts(c, aura_map.get(&c.object_id));
                (head, mid, format!("{}{flags}", Self::owner_mark(c, view_you)))
            })
            .collect();
        // Grouped on owner as well as on the row: a stolen creature is
        // still its owner's (CR 108.3), goes back when the control effect
        // ends (CR 611.2b) and to its owner's graveyard (CR 404.1), so it is
        // not one of its controller's copies however alike the rows read.
        // It merged into them once its `[S]` cleared (#740, the CLI half of
        // #722's `stackKey`), and now stands on its own row, marked
        // `[owned by opp]`, with its id.
        let mut groups: Vec<(usize, (String, String, String), ObjectId, &str, mtg_engine::ids::PlayerId)> =
            Vec::new();
        for (c, p) in creatures.iter().zip(parts) {
            match groups.iter_mut().find(|(_, q, _, _, owner)| *q == p && *owner == c.owner) {
                Some((n, _, _, _, _)) => *n += 1,
                None => groups.push((1, p, c.object_id, c.name.as_str(), c.owner)),
            }
        }
        let shared = |name: &str| groups.iter().filter(|g| g.3 == name).count() > 1;
        groups.iter()
            .map(|(n, (head, mid, tail), id, name, _)| {
                let head = if *n == 1 && shared(name) {
                    format!("{head} (#{})", id.0)
                } else {
                    head.clone()
                };
                (*n, (head, mid.clone(), tail.clone()), *id)
            })
            .collect()
    }

    fn is_legendary(p: &PermanentView) -> bool {
        p.supertypes.contains(&mtg_engine::types::Supertype::Legendary)
    }

    /// " (legendary)" on a non-creature permanent's row, or nothing. A
    /// creature's row carries the word among its abilities instead.
    fn legend_mark(p: &PermanentView) -> &'static str {
        if Self::is_legendary(p) { " (legendary)" } else { "" }
    }

    fn mid_print(out: &mut io::Stdout, col: u16, row: &mut u16, max_w: usize,

                  text: &str, color: Option<Color>, bold: bool) {
        let _ = execute!(out, cursor::MoveTo(col, *row));
        if bold { let _ = execute!(out, SetAttribute(Attribute::Bold)); }
        // Cut by columns and closed, not by characters: "Moan of the
        // Unhallowed {2}{B" left a mana symbol open (#781's review).
        let truncated = Self::clip_closed_or_cut(text, max_w);
        Self::print_with_mana(out, &truncated, color);
        if bold { let _ = execute!(out, SetAttribute(Attribute::Reset)); }
        let _ = execute!(out, ResetColor);
        *row += 1;
    }

    fn print_colored(out: &mut impl Write, color: Color, text: &str) {
        let _ = execute!(out, SetForegroundColor(color), SetAttribute(Attribute::Bold),
            Print(format!("{text}\n")), SetAttribute(Attribute::Reset), ResetColor);
    }

    // ── Card reference panel ──────────────────────────────────────

    /// Build a prioritized, deduplicated list of card data for the reference panel.
    fn build_card_refs(view: &GameView, registry: &mtg_engine::cards::CardRegistry, filter: &str) -> Vec<CardRef> {
        let mut seen: Vec<String> = Vec::new();
        // Card id plus whether the entry is a permanent showing its back
        // face. The panel used to keep ids alone and resolve them with
        // `card_data`, which is always the FRONT face: a transformed
        // Cloistered Youth on the battlefield was described as a Cloistered
        // Youth, `/unholy` found nothing, and the panel listed the same card
        // twice — once for the hand copy and once for the transformed
        // permanent, deduped by the back-face name but rendered from the
        // front (issue #238).
        let mut entries: Vec<(mtg_engine::ids::CardId, bool)> = Vec::new();

        // A double-faced card is listed once, under whichever face was
        // met first: both faces print with every entry, so a Mayor in hand
        // and a transformed Howlpack Alpha on the battlefield are the same
        // panel entry, not two entries each showing both faces.
        fn listed_dfc(
            registry: &mtg_engine::cards::CardRegistry,
            entries: &[(mtg_engine::ids::CardId, bool)],
            card_id: mtg_engine::ids::CardId,
        ) -> bool {
            entries.iter().any(|(id, _)| *id == card_id)
                && registry.get(card_id).is_some_and(|b| b.back_face_data().is_some())
        }

        fn add(
            registry: &mtg_engine::cards::CardRegistry,
            seen: &mut Vec<String>,
            entries: &mut Vec<(mtg_engine::ids::CardId, bool)>,
            name: &str,
            card_id: mtg_engine::ids::CardId,
        ) {
            if !seen.iter().any(|n| n == name) && !listed_dfc(registry, entries, card_id) {
                seen.push(name.to_string());
                entries.push((card_id, false));
            }
        }

        // Priority 0: the cards the question itself shows, in the order they
        // are asked about: the hand Night Terrors has revealed, the cards
        // Forbidden Alchemy looks at. The hand and the library they are in
        // are in no pane, so the menu's name was all that could be read of
        // them, and of a double-faced card the player may look at both sides
        // (CR 712.4).
        let mut shown: Vec<(&ObjectId, &String)> = view.revealed_names.iter()
            .filter(|(id, _)| !view.your_hand.iter().any(|c| c.object_id == **id))
            .collect();
        shown.sort();
        for (_, name) in shown {
            if let Some(card_id) = registry.get_id_by_name(name) {
                add(registry, &mut seen, &mut entries, name, card_id);
            }
        }
        // Priority 1: cards in your hand
        for c in &view.your_hand {
            add(registry, &mut seen, &mut entries, &c.name, c.card_id);
        }
        // Priority 2: cards on the stack, under the card's printed name. An
        // ability's stack name is "X ability", which put nothing for X in
        // `seen`, so the permanent was listed a second time while one of
        // its abilities was on the stack (#697).
        for s in &view.stack {
            let name = registry.card_data(s.card_id).map_or_else(|| s.name.clone(), |d| d.name);
            add(registry, &mut seen, &mut entries, &name, s.card_id);
        }
        // Priority 3 and 4: the battlefield, opponent's first (skip basic
        // lands). A permanent showing its back face is described by that
        // face, which is also the name it is listed under.
        fn add_permanent(
            p: &mtg_engine::view::PermanentView,
            registry: &mtg_engine::cards::CardRegistry,
            seen: &mut Vec<String>,
            entries: &mut Vec<(mtg_engine::ids::CardId, bool)>,
        ) {
            let printed = registry.card_data(p.card_id);
            if printed.as_ref()
                .is_some_and(|d| d.supertypes.contains(&mtg_engine::types::Supertype::Basic))
            {
                return;
            }
            if seen.contains(&p.name) || listed_dfc(registry, entries, p.card_id) { return; }
            seen.push(p.name.clone());
            // The view already resolved the active face's name, so a name
            // that differs from the printed one is a permanent showing its
            // back face.
            let showing_back = printed.is_some_and(|d| d.name != p.name);
            entries.push((p.card_id, showing_back));
        }
        for p in view.battlefield.iter().filter(|p| p.controller != view.you) {
            add_permanent(p, registry, &mut seen, &mut entries);
        }
        for p in view.battlefield.iter().filter(|p| p.controller == view.you) {
            add_permanent(p, registry, &mut seen, &mut entries);
        }
        // Priority 5: graveyard flashback cards (yours)
        for (pid, cards) in &view.graveyards {
            if *pid == view.you {
                for c in cards {
                    if !c.flashback_costs.is_empty() {
                        add(registry, &mut seen, &mut entries, &c.name, c.card_id);
                    }
                }
            }
        }
        // Priority 6: recently seen cards in graveyards (both players,
        // most recent first — instants/sorceries that just resolved,
        // creatures that just died). The graveyard is an ordered pile
        // (CR 404.2) and the engine keeps it in arrival order, so the last
        // entry really is the card that just got there — this used to be an
        // assertion the engine did not honour, and `.rev()` showed whichever
        // card happened to have the highest object id (issue #222).
        for (_, cards) in &view.graveyards {
            for c in cards.iter().rev() {
                add(registry, &mut seen, &mut entries, &c.name, c.card_id);
            }
        }
        // Priority 7: exile (cards that were exiled)
        for c in &view.exile {
            add(registry, &mut seen, &mut entries, &c.name, c.card_id);
        }

        // Look up the face's CardData, filter out basic lands, apply text
        // filter. `/unholy` has to find the Unholy Fiend the battlefield is
        // showing, and must not find it under the front face's name.
        let filter_lower = filter.to_lowercase();
        entries.iter()
            .filter_map(|(id, showing_back)| {
                let behavior = registry.get(*id)?;
                let front = behavior.card_data();
                let back = behavior.back_face_data();
                let (data, other_face) = if *showing_back {
                    (back?, Some(front))
                } else {
                    (front, back)
                };
                let star_pt = behavior.prints_star_pt();
                Some(CardRef { data, star_pt, other_face })
            })
            .filter(|c| !c.data.supertypes.contains(&mtg_engine::types::Supertype::Basic))
            // `/howlpack` finds the Mayor: the panel prints that face too.
            .filter(|c| filter.is_empty()
                || c.data.name.to_lowercase().contains(&filter_lower)
                || c.other_face.as_ref().is_some_and(|f| f.name.to_lowercase().contains(&filter_lower)))
            .collect()
    }

    /// Render the card reference panel in the right column.
    fn render_right_panel(out: &mut io::Stdout, cards: &[CardRef],
                           right_col: u16, right_w: usize, h: usize, filter: &str) {
        if right_w < 10 { return; }

        // Header — full gutter width
        let label = "─── CARDS ";
        let header = format!("{}{}", label, "─".repeat(right_w.saturating_sub(label.chars().count())));
        let _ = execute!(out, cursor::MoveTo(right_col, 0),
            SetAttribute(Attribute::Dim), Print(&header), SetAttribute(Attribute::Reset));

        // Search box below title
        let search_display = if filter.is_empty() {
            format!(" /search{}", " ".repeat(right_w.saturating_sub(8)))
        } else {
            // Clipped to the gutter by display columns: an overlong or
            // wide-character filter used to wrap onto the next terminal row
            // and paint over the STACK panel (#109). Show the TAIL — what
            // the player just typed is the useful part.
            // The same tail as every prompt's echo (#964).
            let text = echo_text(&format!(" /{filter}"), right_w);
            let pad = right_w.saturating_sub(str_cols(&text));
            format!("{}{}", text, " ".repeat(pad))
        };
        let _ = execute!(out, cursor::MoveTo(right_col, 1),
            SetAttribute(Attribute::Dim), Print(&search_display), SetAttribute(Attribute::Reset));

        let content_w = right_w.saturating_sub(1); // text margin

        let mut row: u16 = 2; // cards start below search box
        let max_row = u16::try_from(h).unwrap_or(u16::MAX).saturating_sub(1);

        for card in cards {
            if row >= max_row { break; }
            if !Self::render_card_face(out, right_col, &mut row, max_row, content_w,
                &card.data, card.star_pt, "") { break; }
            // The other face of a double-faced card, headed the way a
            // card's two faces are written: "Mayor of Avabruck // Howlpack
            // Alpha".
            if let Some(other) = &card.other_face {
                if !Self::render_card_face(out, right_col, &mut row, max_row, content_w,
                    other, false, "// ") { break; }
            }

            // Subtle dot separator between cards
            if row < max_row {
                let sep: String = "·".repeat(right_w);
                let _ = execute!(out, cursor::MoveTo(right_col, row),
                    SetAttribute(Attribute::Dim), Print(&sep), SetAttribute(Attribute::Reset));
                row += 1;
            }
        }

        // (search box is at top, no footer needed)
    }

    /// One face of a card in the CARDS panel, from `row` down: name and
    /// cost, type line, keywords, oracle text, flashback. Returns false
    /// once the panel is out of rows.
    #[allow(clippy::too_many_arguments)]
    /// A card face's name-and-cost, type-and-P/T and keyword lines, each
    /// wrapped to `width` columns.
    ///
    /// They were cut at the pane's edge with no marker, mid-symbol: "Liliana
    /// of the Veil {1}{B" for {1}{B}{B} read as a two-mana card, "Creature —
    /// Angel 4/" lost a toughness, and a keyword could vanish whole (#696).
    /// Wrapped at spaces, a cost or a P/T never splits.
    fn card_face_header(data: &mtg_engine::cards::CardData, star_pt: bool, prefix: &str,
                        width: usize) -> [Vec<String>; 3] {
        // Name + cost — or, for a face with no mana cost, the color
        // indicator printed beside its type line in its place (CR
        // 204.2). That is what the physical card does and why the
        // indicator exists: a transformed Gatstaf Howler is green, and
        // with neither a cost nor an indicator on screen its color was
        // unobtainable — which is the whole of what intimidate asks
        // (CR 702.13b, issue #357).
        let cost_str = match data.cost.as_ref() {
            Some(c) => format!(" {c}"),
            None if !data.color_indicator.is_empty() =>
                format!(" ({})", mtg_engine::types::colors_line(&data.color_indicator)
                    .to_lowercase()),
            None => String::new(),
        };
        let name_line = format!("{prefix}{}{}", data.name, cost_str);

        // Type line + P/T, supertypes first (CR 205.4a, issue #333).
        let pt = if star_pt {
            " */*".to_string()
        } else {
            match (data.power, data.toughness) {
                (Some(p), Some(t)) => format!(" {p}/{t}"),
                _ => String::new(),
            }
        };
        let type_line = format!("{}{}", mtg_engine::types::type_line(
            &data.supertypes, &data.card_types, &data.subtypes), pt);

        let kw_rows = if data.keywords.is_empty() {
            Vec::new()
        } else {
            let kw_str: Vec<String> =
                data.keywords.iter().copied().map(keyword_title).collect();
            Self::wrap_row(&kw_str.join(", "), width)
        };
        [Self::wrap_row(&name_line, width), Self::wrap_row(&type_line, width), kw_rows]
    }

    fn render_card_face(out: &mut io::Stdout, right_col: u16, row: &mut u16, max_row: u16,
                        content_w: usize, data: &mtg_engine::cards::CardData, star_pt: bool,
                        prefix: &str) -> bool {
        // Name + cost — or, for a face with no mana cost, the color
        // indicator printed beside its type line in its place (CR
        // 204.2). That is what the physical card does and why the
        // indicator exists: a transformed Gatstaf Howler is green, and
        // with neither a cost nor an indicator on screen its color was
        // unobtainable — which is the whole of what intimidate asks
        // (CR 702.13b, issue #357).
        let [name_rows, type_rows, kw_rows] = Self::card_face_header(data, star_pt, prefix, content_w);
        for line in &name_rows {
            let _ = execute!(out, cursor::MoveTo(right_col, *row), SetAttribute(Attribute::Bold));
            Self::print_with_mana(out, line, None);
            let _ = execute!(out, SetAttribute(Attribute::Reset));
            *row += 1;
            if *row >= max_row { return false; }
        }
        for line in &type_rows {
            let _ = execute!(out, cursor::MoveTo(right_col, *row),
                SetAttribute(Attribute::Dim), Print(line), SetAttribute(Attribute::Reset));
            *row += 1;
            if *row >= max_row { return false; }
        }
        for line in &kw_rows {
            let _ = execute!(out, cursor::MoveTo(right_col, *row),
                SetForegroundColor(Color::Blue), Print(line), ResetColor);
            *row += 1;
            if *row >= max_row { return false; }
        }

        // Oracle text (word-wrapped), minus the lines the panel already
        // prints for itself above and below.
        if !data.oracle_text.is_empty() {
            let kept = Self::card_panel_oracle_lines(
                &data.oracle_text, data.flashback_cost.is_some());
            let text = kept.join("\n");
            if !text.trim().is_empty() {
                let wrapped = Self::wrap_text(text.trim(), content_w);
                for line in wrapped {
                    if *row >= max_row { return false; }
                    let _ = execute!(out, cursor::MoveTo(right_col, *row));
                    Self::print_with_mana(out, &line, None);
                    *row += 1;
                }
            }
        }

        // Flashback cost
        if let Some(fb) = &data.flashback_cost {
            if *row < max_row {
                for line in Self::wrap_row(&format!("Flashback {fb}"), content_w) {
                    if *row >= max_row { return false; }
                    let _ = execute!(out, cursor::MoveTo(right_col, *row));
                    Self::print_with_mana(out, &line, Some(Color::Cyan));
                    *row += 1;
                }
            }
        }
        true
    }

    /// Simple word-wrap for oracle text.
    fn wrap_text(text: &str, width: usize) -> Vec<String> {
        let mut lines = Vec::new();
        for paragraph in text.split('\n') {
            let mut line = String::new();
            for word in paragraph.split_whitespace() {
                if line.is_empty() {
                    line = word.to_string();
                } else if line.len() + 1 + word.len() <= width {
                    line.push(' ');
                    line.push_str(word);
                } else {
                    lines.push(line);
                    line = word.to_string();
                }
            }
            if !line.is_empty() {
                lines.push(line);
            }
        }
        lines
    }

    /// Interactive card search: enters raw mode, reads key-by-key,
    /// re-renders the right panel live, exits on Escape or `/`.
    /// `message` is the prompt's own header — the pending notice, or
    /// `legal.context`, or a chooser's title. It used to be dropped while the
    /// search box was open: the rule above the option list went blank, which
    /// at an ordinary priority menu costs the step name and at a mandatory
    /// prompt costs the question itself, since the description is the only
    /// thing on screen saying what the numbered rows are for (issue #327).
    /// The search overlay changes what is in the CARDS gutter, not what the
    /// game is asking.
    /// Open the card search, or say why it cannot open.
    ///
    /// Returns the notice the caller should show. The search box is part of
    /// the right panel, which is only drawn at >= 100 columns: entering
    /// search mode on a narrower terminal showed nothing at all and
    /// silently swallowed every keystroke until an undiscoverable Esc/Enter
    /// (issue #107). Refusing to enter it fixed the modal half of that and
    /// left the other: the key was still intercepted, and the caller
    /// repainted an identical frame, so `/` was the one key in this CLI
    /// that produced no reaction of any kind — no box, no message, not even
    /// the `Invalid input` every other unusable key gets. A silent
    /// re-render is indistinguishable from a hung game (#76), which is the
    /// rule this was the last violation of (issue #366).
    fn run_card_search(view: &GameView, actions: &[MenuLabel], message: Option<&str>,
                       menu_offset: usize) -> Option<String> {
        if !Self::card_search_fits() {
            return Some(format!(
                "Card search needs a terminal at least {} columns wide; this one is {}.",
                Self::CARD_SEARCH_MIN_COLS, Self::term_width()));
        }

        tui_raw_on();
        // A paste must arrive as one Paste event, never as keystrokes whose
        // embedded newlines exit the search and SUBMIT at the underlying
        // prompt (issue #106; same hardening as read_line, #50).
        let _ = execute!(stdout(), event::EnableBracketedPaste);

        // The filter is scratch state for this one search (it was cleared on
        // entry and exit as a field too) — local, so the search is callable
        // from static prompts like the target choosers (issue #122).
        let mut card_filter = String::new();

        let closed = loop {
            // The box is only drawn at CARD_SEARCH_MIN_COLS, and a resize can
            // take the terminal below that with the search open. Kept open,
            // it repainted a frame with no box and no `[/=search]` hint and
            // took the next answer typed as its filter (issue #958, #107's
            // modal half again). It closes, and says so, instead.
            if !Self::card_search_fits() {
                break Some(format!(
                    "Card search closed: the terminal is now {} columns, and it needs at least {}.",
                    Self::term_width(), Self::CARD_SEARCH_MIN_COLS));
            }

            // Re-render with current filter
            let _ = Self::render_paged(view, Some(actions), message, &view.display_log, &card_filter, None, menu_offset);

            // Move actual cursor to the search box in the right gutter
            let (term_w, _) = terminal::size().unwrap_or((100, 30));
            let w = term_w as usize;
            let gutter_w = w / 5;
            let mid_w = w.saturating_sub(gutter_w * 2 + 2);
            let right_col = u16::try_from(gutter_w + 1 + mid_w + 1).unwrap_or(u16::MAX);
            // After the search box's text as painted: its tail, in columns.
            // Counted in chars past it, the cursor left the gutter once the
            // filter overflowed, and a wide character put it a cell short
            // (#964's review).
            let shown = echo_text(&format!(" /{card_filter}"), gutter_w);
            let cursor_x = right_col + u16::try_from(str_cols(&shown)).unwrap_or(u16::MAX);
            let _ = execute!(stdout(), cursor::MoveTo(cursor_x, 1));
            let _ = stdout().flush();

            // Read one event
            let Some(ev) = read_event_guarded() else { continue };
            // A paste lands in the filter as one event — only its first line,
            // and its newlines never act as Enter (issue #106).
            if let Event::Paste(pasted) = &ev {
                let first = pasted.split(['\r', '\n']).next().unwrap_or("");
                card_filter.push_str(first);
                continue;
            }
            if let Event::Key(KeyEvent { code, modifiers, .. }) = ev {
                match code {
                    KeyCode::Esc | KeyCode::Enter | KeyCode::Char('/') => {
                        break None;
                    }
                    KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                        quit_at_prompt();
                    }
                    KeyCode::Backspace => {
                        card_filter.pop();
                    }
                    // A chord the UI doesn't bind (Ctrl-A, Alt-x, ...) is
                    // ignored, never inserted as its bare character (#51).
                    KeyCode::Char(c) if !modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                        card_filter.push(c);
                    }
                    _ => {}
                }
            }
        };

        let _ = execute!(stdout(), event::DisableBracketedPaste);
        tui_raw_off();
        closed
    }

    /// Interactive target selection for a castable spell.
    ///
    /// `None` abandons the cast with nothing spent. Cancelling is an empty
    /// line, `c`/`cancel`, or the Cancel row, at any chooser — Escape is not
    /// bound anywhere in this CLI, and the doc used to promise it (#288).
    fn choose_targets(view: &GameView, spell: &mtg_engine::actions::CastableSpell) -> Option<Action> {
        use mtg_engine::actions::CastTargetSpec;

        let chosen_targets = match &spell.target_spec {
            CastTargetSpec::NoTargets => vec![],
            CastTargetSpec::SingleTarget(options) => {
                // CR 601.2c: with exactly one legal target the choice is
                // forced, so the row NAMES it (see `cast_row_label`) rather
                // than offering a one-option menu. The silent version cast
                // Brimstone Volley at its own caster off one keypress, with
                // nothing on screen saying so (issue #254).
                let forced = Self::forced_cast_targets(&spell.target_spec);
                if forced.is_empty() {
                    vec![Self::prompt_target(view, options,
                        &format!("{}: select a target", spell.name), CANCEL_CAST)?]
                } else {
                    forced
                }
            }
            CastTargetSpec::TwoTargets { first, second, second_min, second_max } => {
                // The one pair left here is Memory's Journey: its card slot
                // cannot be described until a player is named, so the player
                // is chosen now and the cards on the marking screen the cast
                // then raises. Two slots that can both be described up front
                // are `ChosenAtCast` and never reach this arm.
                let _ = (second, second_min, second_max);
                vec![Self::prompt_target(view, first,
                    &format!("{}: select first of two targets", spell.name), CANCEL_CAST)?]
            }
            CastTargetSpec::ChosenAtCast => {
                // The cast asks for these itself: submit it bare and answer
                // the screen it raises (CR 601.2c). An "up to N" set, a pair
                // of slots asked one at a time, a modal read back off how
                // many were named — all of them.
                //
                // Choosing zero for an "up to N" is a real cast, and is said
                // on that screen by marking none. It is not this branch
                // returning early, which is how it became a silent no-op in
                // issue #49.
                Vec::new()
            }
        };

        // Prompt for sacrifice if the spell has a sacrifice additional cost.
        // CR 601.2h, same rule as the target above: one eligible creature is
        // no choice, and the row names it instead of prompting (#254).
        let chosen_sacrifice = match Self::forced_sacrifice(&spell.sacrifice_options) {
            Some(id) => Some(id),
            None if spell.sacrifice_options.is_empty() => None,
            None => {
                let target = Self::prompt_target(view,
                    &spell.sacrifice_options.iter().map(|&id| mtg_engine::actions::Target::Object(id)).collect::<Vec<_>>(),
                    &format!("{}: choose a creature to sacrifice", spell.name), CANCEL_CAST)?;
                match target {
                    mtg_engine::actions::Target::Object(id) => Some(id),
                    mtg_engine::actions::Target::Player(_) => None,
                    Target::Illegal => None,
                }
            }
        };

        Some(Action::CastSpell {
            object_id: spell.object_id,
            targets: chosen_targets,
            sacrifice: chosen_sacrifice,
            exile_count: None,
            exile_ids: vec![],
            // The cost this entry was offered for: dropping it here charged
            // the normal cost for an alternative-cost entry (issue #128).
            alternative_cost: spell.alternative_cost.clone(),
            tap_plan: spell.tap_plan.clone(),
        })
    }

    /// The distinct target sets and distinct sacrifices an ability offers.
    ///
    /// `option_combos` is the PRODUCT of the two slots — one entry per
    /// (target, sacrifice) pair — and every surface that asks a person or a
    /// model has to take it apart again into the two questions it was built
    /// from. One entry in a list is a forced choice (CR 601.2c and 601.2h:
    /// one legal option is no choice at all), which the row names rather than
    /// offering a one-option screen.
    fn ability_slots(ab: &mtg_engine::actions::ActivatableAbility)
        -> (Vec<Vec<Target>>, Vec<Option<ObjectId>>)
    {
        let mut targets: Vec<Vec<Target>> = Vec::new();
        let mut sacrifices: Vec<Option<ObjectId>> = Vec::new();
        for opt in &ab.option_combos {
            if !targets.contains(&opt.targets) { targets.push(opt.targets.clone()); }
            if !sacrifices.contains(&opt.sacrifice) { sacrifices.push(opt.sacrifice); }
        }
        (targets, sacrifices)
    }

    /// The menu row for one activated ability.
    ///
    /// It carries what activating will do WITHOUT asking again — the same
    /// rule `cast_row_label` follows. A forced target and a forced sacrifice
    /// are named, because a single keypress then commits them; a slot with a
    /// choice left in it is not named here, it is asked for on its own
    /// screen.
    fn ability_row_label(view: &GameView, ab: &mtg_engine::actions::ActivatableAbility) -> MenuLabel {
        let (targets, sacrifices) = Self::ability_slots(ab);
        // The row's identity is the source plus whatever it already commits
        // to — two Wooden Stakes, or one Stake against two identical tokens,
        // collide on the SOURCE as readily as on the target (issue #257).
        let mut ids = vec![ab.object_id.0];
        let (target_suffix, target_anchors) = match targets.as_slice() {
            [only] => {
                ids.extend(only.iter().filter_map(|t| match t {
                    Target::Object(id) => Some(id.0),
                    _ => None,
                }));
                Self::targets_suffix_anchored(view, only)
            }
            _ => (String::new(), Vec::new()),
        };
        // A sacrifice cost with a choice in it (CR 601.2h) is part of what
        // this entry does: Grimgrin's two "Sacrifice another creature"
        // entries differed only in which creature died, with nothing on
        // screen saying so (issue #80). Sacrificing THIS permanent is
        // already in the description, so only name a different one (#141).
        let sac_suffix = match sacrifices.as_slice() {
            [Some(sac)] => {
                ids.push(sac.0);
                if *sac == ab.object_id {
                    ", sacrificing itself".to_string()
                } else {
                    Self::sacrifice_suffix(view, Some(*sac))
                }
            }
            _ => String::new(),
        };
        let name = Self::perm_name(view, ab.object_id);
        let (head, source_at) = if ab.description.is_empty() {
            // The ability's own text is what tells a 2-mana ability from a
            // 5-mana one on the same permanent (#61); without it, say at
            // least which permanent is being activated.
            let lead = "Activate ability: ";
            (format!("{lead}{name}{}", Self::tap_suffix(view, &ab.tap_plan)),
                lead.len() + name.len())
        } else {
            (format!("{name}: {}{}", ab.description, Self::tap_suffix(view, &ab.tap_plan)),
                name.len())
        };
        Self::anchored_label(head, source_at, &target_suffix, &target_anchors, &sac_suffix, ids)
    }

    /// A row of the shape `<head naming the source><targets><sacrifice>`,
    /// with each of `ids` — source, then object targets, then any
    /// sacrifice — anchored just past its own name (issue #619).
    fn anchored_label(
        head: String,
        source_at: usize,
        target_suffix: &str,
        target_anchors: &[usize],
        sac_suffix: &str,
        ids: Vec<u64>,
    ) -> MenuLabel {
        let mut anchors = vec![source_at];
        anchors.extend(target_anchors.iter().map(|a| head.len() + a));
        let mut text = head;
        text.push_str(target_suffix);
        text.push_str(sac_suffix);
        if !sac_suffix.is_empty() {
            anchors.push(text.len());
        }
        MenuLabel { text, ids, anchors }
    }

    /// Ask an activated ability's slots one at a time and build the
    /// activation. `None` abandons it with nothing spent.
    ///
    /// One screen per slot, so the rows track the objects on the board: a
    /// target chooser of `n` rows and a sacrifice chooser of `n` rows, where
    /// listing the combinations was `n x n` (#471).
    fn choose_ability_options(view: &GameView, ab: &mtg_engine::actions::ActivatableAbility)
        -> Option<Action>
    {
        let (targets, _) = Self::ability_slots(ab);
        let chosen_targets = match targets.len() {
            // An untargeted ability, or one the engine offered no combos for.
            0 => Vec::new(),
            1 => targets[0].clone(),
            _ => {
                // An ability fills one target slot (`generate_ability_targets`
                // produces one target per action), so the screen is one row
                // per candidate.
                let options: Vec<Target> =
                    targets.iter().filter_map(|t| t.first().cloned()).collect();
                let picked = Self::prompt_target(view, &options,
                    &format!("{}: select a target", ab.name), CANCEL_ACTIVATION)?;
                targets.into_iter().find(|t| t.first() == Some(&picked))?
            }
        };

        // Only the sacrifices legal alongside the target that was chosen:
        // the two slots are not independent in general, and the product the
        // engine built is where that dependence is recorded.
        let mut sacrifices: Vec<Option<ObjectId>> = Vec::new();
        for opt in ab.option_combos.iter().filter(|o| o.targets == chosen_targets) {
            if !sacrifices.contains(&opt.sacrifice) { sacrifices.push(opt.sacrifice); }
        }
        let chosen_sacrifice = match sacrifices.as_slice() {
            [] => None,
            [only] => *only,
            _ => {
                let options: Vec<Target> = sacrifices.iter().flatten()
                    .map(|&id| Target::Object(id)).collect();
                match Self::prompt_target(view, &options,
                    &format!("{}: choose a creature to sacrifice", ab.name), CANCEL_ACTIVATION)?
                {
                    Target::Object(id) => Some(id),
                    Target::Player(_) | Target::Illegal => None,
                }
            }
        };

        Some(Action::ActivateAbility {
            object_id: ab.object_id,
            ability_index: ab.ability_index,
            targets: chosen_targets,
            tap_plan: ab.tap_plan.clone(),
            sacrifice: chosen_sacrifice,
            // X is asked for by the ChooseXValue prompt the activation
            // raises, not enumerated here.
            x_value: None,
            source_card_id: ab.source_card_id,
        })
    }

    /// The picker rows for a list of targets: the name is the row, the object
    /// is its identity.
    ///
    /// Two rows that read alike but name different objects have to be
    /// tellable apart — two identical tokens in a picker decided whether an
    /// Aura on the stack would fizzle, with nothing on screen saying so
    /// (issue #136). That id used to be appended here, before the renderer
    /// clipped the row, so it was the first thing a clip removed; carrying
    /// the object instead lets the id be added at the width the row is
    /// actually drawn (issue #258).
    fn target_menu_labels(view: &GameView, options: &[mtg_engine::actions::Target]) -> Vec<MenuLabel> {
        options.iter().map(|t| match t {
            mtg_engine::actions::Target::Object(id) => MenuLabel {
                text: Self::perm_name(view, *id),
                ids: vec![id.0],
                anchors: Vec::new(),
            },

            mtg_engine::actions::Target::Player(pid) => MenuLabel::plain(
                if *pid == view.you { "You" } else { "Opponent" }),
            mtg_engine::actions::Target::Illegal =>
                unreachable!("Target::Illegal is substituted at resolution; it is never offered to a player"),
        }).collect()
    }

    /// One reading of a target chooser's input, for all of them.
    ///
    /// The three choosers each had their own rule and a bare Enter meant
    /// three different things: `prompt_target` cancelled, and the two "up to
    /// N" prompts CAST — two lands tapped, the card to the graveyard, or
    /// with flashback exiled forever, from the key a player presses to back
    /// out (issue #288). Enter is the reversible key everywhere in this CLI
    /// (#123), so it is `Cancel` here too, and stopping early keeps its own
    /// row.
    fn parse_target_input(input: &str, n_options: usize, rows: ChooserRows) -> TargetInput {
        let t = input.trim();
        if t.is_empty() {
            return TargetInput::Cancel;
        }
        // Panel keys before the numeric parse, as before.
        if let Some(c) = t.chars().next() {
            if t.chars().count() == 1 && (panel_keys().contains(c) || c == '/') {
                return TargetInput::Panel(c);
            }
        }
        if t == "m" {
            return TargetInput::NextPage;
        }
        if t == "p" {
            return TargetInput::PrevPage;
        }
        if t.eq_ignore_ascii_case("c") || t.eq_ignore_ascii_case("cancel") {
            return TargetInput::Cancel;
        }
        if rows == ChooserRows::DoneThenCancel && t.eq_ignore_ascii_case("done") {
            return TargetInput::Done;
        }
        if let Ok(idx) = t.parse::<usize>() {
            if idx < n_options {
                return TargetInput::Pick(idx);
            }
            return match (rows, idx - n_options) {
                (ChooserRows::CancelOnly, 0) => TargetInput::Cancel,
                (ChooserRows::DoneThenCancel, 0) => TargetInput::Done,
                (ChooserRows::DoneThenCancel, 1) => TargetInput::Cancel,
                _ => TargetInput::Invalid,
            };
        }
        TargetInput::Invalid
    }

    /// The rows a target chooser shows: the targets, then its trailing rows.
    ///
    /// Every chooser ends in a Cancel row. Making that unconditional here is
    /// what stops the next one being written without an exit — the "up to N"
    /// second slot of a two-target spell had none at all (issue #288).
    fn chooser_labels(view: &GameView, options: &[mtg_engine::actions::Target], rows: ChooserRows,
        cancel: &str) -> Vec<MenuLabel>
    {
        let mut labels = Self::target_menu_labels(view, options);
        match rows {
            ChooserRows::CancelOnly => labels.push(MenuLabel::plain(cancel)),
            ChooserRows::DoneThenCancel => {
                labels.push(MenuLabel::plain("Done (cast with targets chosen so far)"));
                labels.push(MenuLabel::plain(cancel));
            }
        }
        labels
    }

    /// Run one target chooser to an answer.
    fn run_target_chooser(
        view: &GameView,
        options: &[mtg_engine::actions::Target],
        label: &str,
        rows: ChooserRows,
        cancel: &str,
    ) -> UpToPick {
        let labels = Self::chooser_labels(view, options, rows, cancel);
        let mut notice: Option<String> = None;
        // A chooser longer than the pane pages like the priority menu does.
        // It drew the "m = next page" marker and had no offset to advance,
        // so every option past the first page — the Cancel row included —
        // was reachable only by typing a number that was not on the screen
        // (issue #261).
        let mut menu_offset = 0usize;
        loop {
            let title = notice.take().map_or_else(|| label.to_string(),
                |n| format!("{n} — {label}"));
            let page = std::cell::RefCell::new(Self::render_paged(
                view, Some(&labels), Some(&title), &view.display_log, "", None, menu_offset));
            // A resize repaints the chooser for the new size, as the menu
            // and combat readers do since #250; this one kept the frame
            // drawn for the old width until a keystroke (#700). The page it
            // draws is the one m/p then turn: paging by the page measured
            // before the resize skipped rows or did nothing (#780).
            let input = Self::read_line_redrawing("", &|| {
                let title = if unheld(Some("")).is_some() { title.as_str() } else { label };
                *page.borrow_mut() = Self::render_paged(
                    view, Some(&labels), Some(title), &view.display_log, "", None, menu_offset);
            });
            let page = page.take();
            match Self::parse_target_input(&input, options.len(), rows) {
                TargetInput::Pick(idx) => return UpToPick::Pick(options[idx].clone()),
                TargetInput::Done => return UpToPick::Done,
                TargetInput::Cancel => return UpToPick::Cancel,
                TargetInput::NextPage => {
                    menu_offset = Self::next_menu_offset(menu_offset, page.shown, labels.len());
                }
                TargetInput::PrevPage => {
                    menu_offset = Self::prev_menu_offset_lines(&page.heights, page.avail, menu_offset, page.marker_h);
                }

                // Info panes + card search: a player wants their graveyard
                // exactly when choosing a target (issue #122).
                TargetInput::Panel(c) => {
                    match c {
                        'l' => Self::show_log(&view.display_log),
                        'g' => Self::show_graveyards(view),
                        'e' => Self::show_exile(view),
                        'd' => Self::show_deck_browser(view),
                        'i' => Self::show_battlefield_inspector(view),
                        's' => Self::show_stack(view),
                        _ => notice = Self::run_card_search(view, &labels, Some(&title), menu_offset),
                    }
                }
                // A silent re-render is indistinguishable from a hung game —
                // same rule as the main menu (#76, issue #122).
                TargetInput::Invalid => {
                    // The Cancel row's own words: at an ability's chooser it
                    // abandons an activation, not a cast (#613).
                    notice = Some(format!(
                        "Invalid input '{}' — enter a number 0-{}, or c to {}",
                        quote_input(&input), labels.len() - 1, cancel.to_lowercase()));
                }
            }
        }
    }

    /// Prompt the user to pick one target from a list. `None` abandons the
    /// cast with nothing spent.
    fn prompt_target(view: &GameView, options: &[mtg_engine::actions::Target], label: &str,
        cancel: &str) -> Option<mtg_engine::actions::Target>
    {
        match Self::run_target_chooser(view, options, label, ChooserRows::CancelOnly, cancel) {
            UpToPick::Pick(t) => Some(t),
            // `Done` is not offered by this chooser.
            UpToPick::Done | UpToPick::Cancel => None,
        }
    }


    // ── Action formatting ──────────────────────────────────────────

    /// Format a tap plan as a compact string like "2x Plains, Hinterland Harbor".
    /// " (tap Forest, 2x Plains)", or nothing for a plan that taps nothing.
    ///
    /// A cast row has always said what it taps, and an ability row never
    /// did, though the engine puts the plan on the offer for exactly that
    /// (issue: a Gavony Township offered on a board that could not pay for
    /// it was indistinguishable from one that could).
    fn tap_suffix(view: &GameView, tap_plan: &[(ObjectId, usize)]) -> String {
        let tap_str = Self::format_tap_plan(view, tap_plan);
        if tap_str.is_empty() { String::new() } else { format!(" (tap {tap_str})") }
    }

    fn format_tap_plan(view: &GameView, tap_plan: &[(ObjectId, usize)]) -> String {
        if tap_plan.is_empty() { return String::new(); }
        let mut name_counts: Vec<(String, usize)> = Vec::new();
        for &(source_id, _) in tap_plan {
            let name = Self::perm_name(view, source_id);
            if let Some(entry) = name_counts.iter_mut().find(|(n, _)| *n == name) {
                entry.1 += 1;
            } else {
                name_counts.push((name, 1));
            }
        }
        name_counts.iter()
            .map(|(name, count)| {
                if *count > 1 { format!("{count}x {name}") } else { name.clone() }
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// A combat-list entry for `id`, disambiguated against `others`.
    ///
    /// The three combat lists rendered `<name> <P/T> (your|opp)` and nothing
    /// else: two same-named attackers were byte-identical even when one of
    /// them had damage marked and would die to the block (issue #268), an
    /// attacker aimed at a planeswalker looked exactly like one aimed at the
    /// player (issue #219), and the keywords the block turns on were not
    /// there either (issue #243). All of it is public information at the
    /// moment the defender has to use it.
    /// The entry as it would read with no width limit. The screen goes
    /// through [`combat_row`](Self::combat_row), which clamps it; this is
    /// what the tests about *what an entry says* read, so they can state
    /// that without stating a width too.
    /// A combat-list entry, whole: the creature, its live abilities, its
    /// damage, what it is attacking, and the id when a twin needs it.
    fn combat_entry(view: &GameView, id: ObjectId, others: &[ObjectId]) -> String {

        let (head, elastic, tail) = Self::combat_entry_parts(view, id, others);
        format!("{head}{elastic}{tail}")
    }

    /// The same entry, split the way [`elide_middle`](Self::elide_middle)
    /// wants it: what must survive, what may be cut, and what must survive at
    /// the end.
    ///
    /// The combat lists were emitted at their natural length while the
    /// battlefield rows beside them were already clamped (#244). An Elite
    /// Inquisitor's abilities are 100 columns of suffix on their own, so its
    /// row ran through the pane's right border and overwrote the CARDS pane
    /// on exactly the line the defender was reading (issue #328).
    ///
    /// What may be cut is the ability list — long, and the only part with a
    /// natural middle. What may not is the name and P/T (which say what the
    /// creature is), what the creature may not do this turn (#504, #510),
    /// the attack target (CR 508.1b: it decides how the creature should be
    /// blocked) and the `(#id)` disambiguator, which is the whole reason
    /// two identical rows can be told apart (#136).
    fn combat_entry_parts(view: &GameView, id: ObjectId, others: &[ObjectId])
        -> (String, String, String)
    {
        let perm = view.battlefield.iter().find(|p| p.object_id == id);
        let head = Self::perm_name(view, id);
        let mut elastic = String::new();
        let mut tail = String::new();
        if let Some(p) = perm {
            let mut abilities: Vec<String> = p.keywords.iter()
                .map(|k| k.label().to_string())
                .collect();
            abilities.extend(p.protections.iter().cloned());
            if !abilities.is_empty() {
                elastic.push_str(&format!(" ({})", abilities.join(", ")));
            }
            // A restriction is live state, not printed-card text, so it
            // rides in the tail here for the same reason it does on the
            // battlefield row: last in the ability list it was the first
            // thing elision took, on the one list read to decide a legal
            // attack or block (#510).
            if !p.restrictions.is_empty() {
                tail.push_str(&format!(" [{}]", p.restrictions.join(", ")));
            }
            if p.damage_marked > 0 {
                tail.push_str(&format!(" ({}d)", p.damage_marked));
            }
            // CR 508.1b: each attacker attacks a player or a planeswalker of
            // its own, and which one decides how it should be blocked.
            if let Some(mtg_engine::view::AttackTarget::Planeswalker(walker)) = &p.attacking {
                let name = view.battlefield.iter()
                    .find(|w| w.object_id == *walker)
                    .map_or_else(|| "a planeswalker".to_string(), |w| {
                        let loyalty = w.counters.get(&mtg_engine::types::CounterType::Loyalty)
                            .copied().unwrap_or(0);
                        format!("{} [{loyalty} loyalty]", w.name)
                    });
                tail.push_str(&format!(" -> {name}"));
            }
            // CR 506.4c: it may still be blocked, and deals no combat damage
            // if it is not.
            if p.attacking == Some(mtg_engine::view::AttackTarget::Nothing) {
                tail.push_str(" -> nothing");
            }
        }
        // Two entries that still read the same are told apart by object id,
        // the way the target pickers already do it (#136).
        let collides = others.iter().any(|&other| {
            other != id && Self::combat_entry_base(view, other) == Self::combat_entry_base(view, id)
        });
        if collides {
            tail.push_str(&format!(" (#{})", id.0));
        }
        (head, elastic, tail)
    }

    /// A combat-list row laid out for the pane it is drawn in: the entry
    /// wrapped under a hanging indent, and the caller's coloured note —
    /// `[MUST ATTACK]`, `[needs N+ blockers]`, `(can block: …)` — on the
    /// end of the last line when it fits there, on a line of its own when
    /// it does not. Nothing is cut (issues #328, #318).
    ///
    /// `prefix_w` is the width of the row's own `"  N: "`; `panel_w` the
    /// pane's content width, passed in rather than measured so the widths
    /// that matter can be stated in a test without a terminal.
    fn combat_row_layout(view: &GameView, id: ObjectId, others: &[ObjectId],
                         prefix_w: usize, note: &str, panel_w: usize) -> CombatRowLayout {
        let budget = panel_w.saturating_sub(prefix_w).max(1);
        let lines = Self::wrap_row(&Self::combat_entry(view, id, others), budget);
        let last = lines.last().map_or(0, |l| str_cols(l));
        let note_lines = if note.is_empty() {
            Vec::new()
        } else if last + str_cols(note) <= budget {
            Vec::new()
        } else {
            Self::wrap_row(note.trim_start(), budget)
        };
        CombatRowLayout { lines, note: note.to_string(), note_lines }
    }

    /// Paint one laid-out combat row at `(col, r)`, the index in bold and
    /// the note in `note_color`, advancing `r` past every line it used.
    fn draw_combat_row(out: &mut io::Stdout, col: u16, r: &mut u16, index: usize,
                       prefix_w: usize, layout: &CombatRowLayout, note_color: Color) {
        let indent = " ".repeat(prefix_w);
        for (k, line) in layout.lines.iter().enumerate() {
            let _ = execute!(out, cursor::MoveTo(col, *r));
            if k == 0 {
                let _ = execute!(out, SetAttribute(Attribute::Bold), Print(format!("  {index}")),
                    SetAttribute(Attribute::Reset), Print(": "));
            } else {
                let _ = execute!(out, Print(&indent));
            }
            let _ = execute!(out, Print(line));
            if k == layout.lines.len() - 1 && layout.note_lines.is_empty() && !layout.note.is_empty() {
                let _ = execute!(out, SetForegroundColor(note_color), Print(&layout.note), ResetColor);
            }
            *r += 1;
        }
        for line in &layout.note_lines {
            let _ = execute!(out, cursor::MoveTo(col, *r), Print(&indent),
                SetForegroundColor(note_color), Print(line), ResetColor);
            *r += 1;
        }
    }


    /// The part of a combat entry that decides whether two rows collide.
    fn combat_entry_base(view: &GameView, id: ObjectId) -> String {
        let perm = view.battlefield.iter().find(|p| p.object_id == id);
        let damage = perm.map_or(0, |p| p.damage_marked);
        let attacking = perm.and_then(|p| p.attacking.clone());
        format!("{}|{damage}|{attacking:?}", Self::perm_name(view, id))
    }

    fn perm_name(view: &GameView, id: ObjectId) -> String {
        view.battlefield.iter()
            .find(|p| p.object_id == id)
            .map(|p| {
                let mut pt = match (p.effective_power, p.effective_toughness) {
                    (Some(pw), Some(t)) => format!(" {pw}/{t}"),
                    _ => String::new(),
                };
                // A planeswalker row says what a creature row's P/T says:
                // its loyalty, as the battlefield pane prints it, and whether
                // its loyalty ability is spent this turn. The legend rule's
                // two Lilianas were "(#2)" and "(#3)" beside a pane with no
                // ids, and those two facts are what the choice turns on
                // (#981).
                if p.card_types.contains(&CardType::Planeswalker) {
                    let l = p.counters.get(&mtg_engine::types::CounterType::Loyalty)
                        .copied().unwrap_or(0);
                    pt.push_str(&format!(" [{l} loyalty{}]",
                        if p.once_per_turn_used { ", activated this turn" } else { "" }));
                }
                // Lands carry the marker too: "Destroy target land" offered
                // your own and the opponent's Islands as byte-identical menu
                // lines (issue #100).
                let owner = if p.controller == view.you { "your" } else { "opp" };
                format!("{}{} ({})", p.name, pt, owner)
            })
            .or_else(|| view.your_hand.iter()
                .find(|c| c.object_id == id)
                .map(|c| c.name.clone()))
            .or_else(|| view.stack.iter()
                .find(|s| s.object_id == id)
                .map(|s| s.name.clone()))
            // Cards a choice can name live beyond the battlefield/hand/stack:
            // the library (search effects), graveyards (flashback, reanimation),
            // and the revealed-names map the view builds for pending choices.
            // Falling through to the raw obj#NN id made the look-at-top-N
            // picker unreadable (issue #38).
            .or_else(|| view.your_library_cards.iter()
                .find(|c| c.object_id == id)
                .map(|c| c.name.clone()))
            .or_else(|| Self::graveyard_owner(view, id).map(|(c, tag)|
                format!("{} ({tag})", c.name)))
            // Exile is a public zone and belongs on this list beside the
            // graveyards — it was the one zone missing, and Runic Repetition
            // is the only card in the pool whose targets live there, so the
            // hole showed up as an unplayable card: every place the CLI named
            // its target printed `obj#NN`, and no pane anywhere shows object
            // ids (issue #332, the same hole #38 closed for the library).
            // It says whose exile, as a graveyard card says whose graveyard
            // (#669): the exile view lists cards by owner with no ids, and
            // two same-named exiled cards read alike as targets (#828).
            .or_else(|| view.exile.iter()
                .find(|c| c.object_id == id)
                .map(|c| format!("{} ({})", c.name,
                    if c.owner == view.you { "your exile" } else { "opp exile" })))
            .or_else(|| view.revealed_names.get(&id).cloned())
            .unwrap_or_else(|| format!("{id}"))
    }

    /// The key hints under a menu.
    ///
    /// A target chooser printed no `enter=` hint of any kind, so the one key
    /// that abandons a cast was advertised nowhere on the screen a player
    /// was staring at (issue #288). The chooser is recognised by its last
    /// row, the way the priority menu is recognised by its first — matched
    /// exactly, so the resolution menu's own "Cancel cast" row is not
    /// mistaken for one.
    fn menu_hints(labels: &[MenuLabel], has_right: bool) -> String {
        let has_pass = labels.first().is_some_and(|l| l.full() == "Pass priority");
        let is_chooser = labels.last()
            .is_some_and(|l| l.full() == CANCEL_CAST || l.full() == CANCEL_ACTIVATION);
        // The `/` search lives in the right panel, which only exists at
        // >= 100 columns — advertising it below that put users into an
        // invisible modal mode that swallowed keystrokes (issue #107).
        let mut line = String::from("  ");
        if has_pass {
            line.push_str("[enter=pass] [f=auto-pass] ");
        } else if is_chooser {
            line.push_str("[enter=cancel] ");
        }
        if has_right {
            line.push_str("[/=search] ");
        }
        // The viewers and the pager come from the one table, so this line
        // and the combat prompts' cannot drift apart again (#366).
        line.push_str(viewer_hints('p').trim_start());
        line
    }

    /// The rows of a menu as they read, with any two that read the same
    /// told apart.
    ///
    /// Rows whose identity objects are the same are genuinely
    /// interchangeable and are left alike (that is #54's collapse); rows
    /// that name different objects get those objects' ids, the #136/#100
    /// convention — two Wooden Stakes, or one Stake offered against two
    /// identical tokens, read the same and are not the same (issue #257).
    pub(crate) fn menu_row_texts(labels: &[MenuLabel]) -> Vec<String> {
        let plain: Vec<String> = labels.iter().map(MenuLabel::full).collect();
        let mut out = plain.clone();
        let mut handled = vec![false; out.len()];
        for k in 0..out.len() {
            if handled[k] { continue; }
            let group: Vec<usize> = (k..out.len()).filter(|&j| out[j] == out[k]).collect();
            for &j in &group { handled[j] = true; }
            if group.len() < 2 { continue; }
            // The id positions on which this group is not unanimous are
            // exactly what distinguishes its members.
            let width = group.iter().map(|&j| labels[j].ids.len()).max().unwrap_or(0);
            let differing: Vec<usize> = (0..width)
                .filter(|&p| group.iter().any(|&j| labels[j].ids.get(p) != labels[group[0]].ids.get(p)))
                .collect();
            if differing.is_empty() { continue; }
            for &j in &group {
                // Each id goes next to the name it identifies (#619); one
                // with no known place goes at the end, as they all used to.
                let text = &plain[j];
                let mut placed: Vec<(usize, u64)> = differing.iter()
                    .filter_map(|&p| labels[j].ids.get(p).map(|&id|
                        (labels[j].anchors.get(p).copied()
                            .filter(|&a| a <= text.len() && text.is_char_boundary(a))
                            .unwrap_or(text.len()), id)))
                    .collect();
                if placed.is_empty() { continue; }
                placed.sort_by_key(|&(at, _)| at);
                let mut row = String::new();
                let mut from = 0;
                let mut k = 0;
                while k < placed.len() {
                    let at = placed[k].0;
                    let mut here = Vec::new();
                    while k < placed.len() && placed[k].0 == at {
                        here.push(format!("#{}", placed[k].1));
                        k += 1;
                    }
                    row.push_str(&text[from..at]);
                    row.push_str(&format!(" ({})", here.join(" ")));
                    from = at;
                }
                row.push_str(&text[from..]);
                out[j] = row;
            }
        }
        out
    }

    /// How many lands-summary entries to print on a line of `max_w`
    /// columns that starts `prefix` columns in, given each entry's width
    /// (its leading ", " included). When not all fit, enough are dropped
    /// that ", +N more" fits after the last one shown: printing nothing
    /// when the marker did not fit made the line read as complete with a
    /// land missing from it (issue #680).
    fn lands_that_fit(prefix: usize, entry_lens: &[usize], max_w: usize) -> usize {
        let total: usize = entry_lens.iter().sum();
        if prefix + total <= max_w {
            return entry_lens.len();
        }
        let mut spent: Vec<usize> = vec![prefix];
        for len in entry_lens {
            spent.push(spent.last().unwrap() + len);
        }
        (0..entry_lens.len()).rev()
            .find(|&k| {
                let sep = if k > 0 { 2 } else { 0 };
                let more = sep + format!("+{} more", entry_lens.len() - k).chars().count();
                spent[k] + more <= max_w
            })
            .unwrap_or(0)
    }

    /// One menu row broken into lines of at most `width` display columns,
    /// losing nothing (issue #318).
    ///
    /// A row breaks after a comma before it breaks at a space: the rows
    /// that overflow in practice are lists — "Bottom A, B, C", "tap
    /// Mountain, Mountain, Forest" — and a list reads as a list when each
    /// line ends on an item. The longest comma-terminated prefix that fits
    /// is taken; failing a comma, the longest space-terminated one; failing
    /// any space, the word is cut at the column. Measured in display
    /// columns, not chars, so a wide-character name wraps where it should
    /// (#109, #53).
    fn wrap_row(text: &str, width: usize) -> Vec<String> {
        if width == 0 || text.is_empty() {
            return vec![text.to_string()];
        }
        let mut lines = Vec::new();
        let mut rest = text;
        loop {
            if str_cols(rest) <= width {
                lines.push(rest.to_string());
                return lines;
            }
            // Byte offsets, with the columns used up to each char, so the
            // break candidates are found in one pass. A comma counts as a
            // break as soon as the comma itself fits — the space after it
            // is swallowed by the break, so it need not.
            let mut cols = 0;
            let mut last_comma: Option<(usize, usize)> = None; // (byte index just after ',', cols to it)
            let mut last_space: Option<usize> = None; // byte index of ' '
            let mut hard_end = rest.len();
            let mut it = rest.char_indices().peekable();
            while let Some((i, c)) = it.next() {
                let w = col_width(c);
                if cols + w > width {
                    hard_end = i;
                    break;
                }
                cols += w;
                match c {
                    ' ' if i > 0 => last_space = Some(i),
                    // A comma that separates items, not one inside a number
                    // or inside an activation cost.
                    ',' if i > 0
                        && it.peek().is_none_or(|&(_, next)| next == ' ')
                        && !Self::comma_is_inside_a_cost(&rest[i + 1..]) => {
                        last_comma = Some((i + 1, cols));
                    }
                    _ => {}
                }
            }
            // A comma is the better break only in the back half of the row. A
            // card name has its own comma — "Mikaeus, the Lunarch" — and
            // preferring the last comma anywhere broke the row eight columns
            // in, with the name split across two lines and the first one
            // nearly empty, though a space fitted at column 80 (#701). So
            // does a sentence's comma early in an effect.
            let comma = last_comma
                .filter(|&(_, at)| at * 2 >= width || last_space.is_none())
                .map(|(i, _)| i);
            // Never inside a card name that has its own comma. Past the
            // front half the rule above takes any comma, and a name that
            // came late in the row — "…targeting Mikaeus, the Lunarch" —
            // was split at its comma (#776). Inside such a name the break
            // falls back to the space before it, or to the comma or space
            // the scan found before that.
            let pick = comma.or(last_space).unwrap_or(hard_end);
            let cut = match Self::comma_name_spans(rest).iter()
                .filter(|&&(a, b)| a < pick && pick < b).map(|&(a, _)| a).min()
            {
                Some(a) if a > 0 => a,
                // A name that starts the row and is wider than it: nothing
                // better than splitting it.
                _ => pick,
            };
            let (line, tail) = rest.split_at(cut);
            lines.push(line.trim_end().to_string());
            rest = tail.trim_start();
            if rest.is_empty() {
                return lines;
            }
        }
    }

    /// The byte spans of `text` that are card names with a comma in them
    /// ("Mikaeus, the Lunarch", "Grimgrin, Corpse-Born"): a row is never
    /// broken inside one (#776). The names are every face in the card pool
    /// that has a comma, so a new one needs no change here.
    fn comma_name_spans(text: &str) -> Vec<(usize, usize)> {
        static NAMES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
        let names = NAMES.get_or_init(|| {
            let reg = mtg_engine::cards::CardRegistry::with_all_cards();
            let mut names: Vec<String> = reg.all_face_names().into_iter()
                .filter(|n| n.contains(", "))
                .map(str::to_string)
                .collect();
            names.sort();
            names.dedup();
            names
        });
        if !text.contains(", ") {
            return Vec::new();
        }
        names.iter()
            .flat_map(|n| text.match_indices(n.as_str()).map(move |(i, m)| (i, i + m.len())))
            .collect()
    }

    /// Whether the comma just before `after` separates the parts of an
    /// activation cost — `{1}, {T}: …`, `Morbid — {T}, Tap two untapped
    /// creatures you control: …` — rather than items of a list. The cost
    /// clause runs to its `:`, so a comma is inside one when that colon
    /// comes before anything that would close or separate a list item.
    /// Breaking there left the source and half its cost on one line and the
    /// rest of the cost and the whole effect on the next, with most of the
    /// first line empty (issue #633).
    ///
    /// The scan runs past further commas: a cost can have three parts —
    /// `{W}{U}, {T}, Exile a creature from graveyard: …` — and its first
    /// comma is followed by another before the colon (issue #681). A list
    /// item is closed by a parenthesis (`tap Mountain (your), …`) or by the
    /// end of the row, never by a colon, so a list still breaks.
    fn comma_is_inside_a_cost(after: &str) -> bool {
        after.chars()
            .find(|c| matches!(c, ':' | '(' | ')'))
            .is_some_and(|c| c == ':')
    }

    /// Every menu row wrapped to `width` columns: one `Vec` of lines per row,
    /// rows that read the same already told apart by id.
    fn wrap_menu_rows(labels: &[MenuLabel], width: usize) -> Vec<Vec<String>> {
        Self::menu_row_texts(labels).iter()
            .map(|text| Self::wrap_row(text, width))
            .collect()
    }


    /// " targeting X" for an action's chosen targets, or "" when untargeted.
    /// The legal-action list pre-expands one entry per target, so a label
    /// that omits the target renders identical menu lines whose choice
    /// silently decides who gets hit — twice a self-hit in real games
    /// (issue #36).
    fn targets_suffix(view: &GameView, targets: &[Target]) -> String {
        Self::targets_suffix_anchored(view, targets).0
    }

    /// `targets_suffix`, plus where each OBJECT target's name ends in it
    /// (byte offsets into the suffix) — the places a disambiguating id
    /// belongs (issue #619). Players carry no id and get no entry.
    fn targets_suffix_anchored(view: &GameView, targets: &[Target]) -> (String, Vec<usize>) {
        if targets.is_empty() {
            return (String::new(), Vec::new());
        }
        let mut text = String::from(" targeting ");
        let mut anchors = Vec::new();
        for (i, t) in targets.iter().enumerate() {
            if i > 0 {
                text.push_str(", ");
            }
            match t {
                Target::Object(id) => {
                    text.push_str(&Self::perm_name(view, *id));
                    anchors.push(text.len());
                }
                Target::Player(pid) =>
                    text.push_str(if *pid == view.you { "you" } else { "opponent" }),
                Target::Illegal => unreachable!("Target::Illegal is substituted at resolution; it is never offered to a player"),
            }
        }
        (text, anchors)
    }

    /// The targets a cast row will hit WITHOUT asking, or empty when a
    /// chooser will run.
    ///
    /// With exactly one legal target the choice is forced (CR 601.2c), so
    /// the CLI takes it rather than offering a one-option menu — but the row
    /// then has to SAY which one, or a single keypress commits a target the
    /// player was never shown. Brimstone Volley whose only legal target was
    /// its own caster read exactly like one aimed at the opponent (issue
    /// #254). `TwoTargets` and `UpToTargets` always prompt.
    fn forced_cast_targets(spec: &mtg_engine::actions::CastTargetSpec) -> Vec<Target> {
        match spec {
            mtg_engine::actions::CastTargetSpec::SingleTarget(o) if o.len() == 1 =>
                vec![o[0].clone()],
            _ => Vec::new(),
        }
    }

    /// The creature a cast will sacrifice WITHOUT asking (CR 601.2h) — one
    /// eligible creature is no choice at all, and the row names it.
    fn forced_sacrifice(options: &[ObjectId]) -> Option<ObjectId> {
        match options {
            [only] => Some(*only),
            _ => None,
        }
    }

    /// ", sacrificing X" for a cast or ability row, or "" when nothing is
    /// sacrificed.
    fn sacrifice_suffix(view: &GameView, sacrifice: Option<ObjectId>) -> String {
        sacrifice.map_or_else(String::new,
            |id| format!(", sacrificing {}", Self::perm_name(view, id)))
    }

    /// The menu row for one way to cast one spell.
    ///
    /// It carries what the cast will do without asking again: the forced
    /// target, the forced sacrifice, and — when the cost still has a choice
    /// in it — that there is one to make.
    fn cast_row_label(view: &GameView, cs: &mtg_engine::actions::CastableSpell) -> MenuLabel {
        let verb = if cs.is_flashback { "Flashback" } else { "Cast" };
        let zone_note = if cs.from_graveyard { " from graveyard" } else { "" };
        let mut notes: Vec<String> = Vec::new();
        // What the row charges, in the one wording every surface uses
        // (`crate::cast_cost_note`, issue #611).
        if let Some(note) = crate::cast_cost_note(cs) { notes.push(note); }
        // The additional cost is the whole reason two ways to cast the same
        // card are not interchangeable — but once the cost is forced, the
        // tail names the creature instead, which says strictly more.
        let forced_sac = Self::forced_sacrifice(&cs.sacrifice_options);
        if forced_sac.is_none() {
            if let Some(extra) = &cs.additional_cost_label {
                notes.push(extra.clone());
            }
        }
        let tap_str = Self::format_tap_plan(view, &cs.tap_plan);
        if !tap_str.is_empty() {
            notes.push(format!("tap {tap_str}"));
        }
        let forced_targets = Self::forced_cast_targets(&cs.target_spec);
        let mut ids = vec![cs.object_id.0];
        ids.extend(forced_targets.iter().filter_map(|t| match t {
            Target::Object(id) => Some(id.0),
            _ => None,
        }));
        if let Some(sac) = forced_sac { ids.push(sac.0); }
        let notes = if notes.is_empty() {
            String::new()
        } else {
            format!(" ({})", notes.join(", "))
        };
        let (target_suffix, target_anchors) = Self::targets_suffix_anchored(view, &forced_targets);
        Self::anchored_label(
            format!("{verb} {}{zone_note}{notes}", cs.name),
            verb.len() + 1 + cs.name.len(),
            &target_suffix, &target_anchors,
            &Self::sacrifice_suffix(view, forced_sac),
            ids)
    }


    fn format_action(view: &GameView, action: &Action) -> String {
        match action {
            Action::PassPriority => "Pass priority".into(),
            // Never offered: the harness stopping is not a menu row (#233).
            Action::AbandonGame => "Abandon game".into(),
            // Never offered either: the harness ends a stalled seat's game
            // (#742).
            Action::Forfeit => "Forfeit (the seat stopped answering)".into(),
            Action::PlayLand { object_id } =>
                format!("Play land {}", Self::perm_name(view, *object_id)),
            Action::CastSpell { object_id, targets, tap_plan, sacrifice, .. } => {
                // The same shape as the ability rows and the collapsed cast
                // rows: what it casts, what it costs, what it hits, what it
                // kills. It used to spell the targets its own way and never
                // mention the sacrifice at all (#254).
                let name = Self::perm_name(view, *object_id);
                let tap_suffix = Self::tap_suffix(view, tap_plan);
                format!("Cast {name}{tap_suffix}{}{}",
                    Self::targets_suffix(view, targets),
                    Self::sacrifice_suffix(view, *sacrifice))
            }
            Action::ActivateManaAbility { object_id, ability_index } => {
                // Name the mana this entry makes: a dual land's two abilities
                // rendered as byte-identical rows, a filter land's as six,
                // with no way to choose a colour (issue #118).
                match view.mana_ability_description(*object_id, *ability_index) {
                    Some(d) => format!("Tap {}: {}", Self::perm_name(view, *object_id), d),
                    None => format!("Tap {} for mana", Self::perm_name(view, *object_id)),
                }
            }
            Action::ActivateAbility { object_id, targets, tap_plan, .. } =>
                format!("Activate ability: {}{}{}", Self::perm_name(view, *object_id),
                    Self::tap_suffix(view, tap_plan),
                    Self::targets_suffix(view, targets)),
            Action::DeclareAttackers { attackers, planeswalker_attacks } => {
                if attackers.is_empty() && planeswalker_attacks.is_empty() { "Don't attack".into() }
                else {
                    let names: Vec<String> = attackers.iter()
                        .map(|(id, _)| Self::perm_name(view, *id)).collect();
                    format!("Attack with {}", names.join(", "))
                }
            }
            Action::DeclareBlockers { assignments } => {
                if assignments.is_empty() { "Don't block".into() }
                else {
                    let descs: Vec<String> = assignments.iter()
                        .map(|(b, a)| format!("{} blocks {}", Self::perm_name(view, *b), Self::perm_name(view, *a)))
                        .collect();
                    format!("Block: {}", descs.join(", "))
                }
            }
            Action::DiscardCards { cards } => {
                let names: Vec<String> = cards.iter()
                    .map(|id| Self::perm_name(view, *id)).collect();
                format!("Discard {}", names.join(", "))
            }
            Action::MulliganKeep => "Keep opening hand".into(),
            Action::MulliganMull => "Mulligan".into(),
            Action::BottomCards { cards } => {
                let names: Vec<String> = cards.iter()
                    .map(|id| Self::perm_name(view, *id)).collect();
                format!("Bottom {}", names.join(", "))
            }
            Action::Concede => "Concede".into(),
            // Never offered: the game's runner names who concedes.
            Action::PlayerConcedes { player } => format!("p{} concedes", player.0),
            Action::ActivateLoyaltyAbility { object_id, ability_index, targets } => {
                // Name the ability, not its index: "loyalty ability 1" told
                // the player nothing, and two abilities rendered identically
                // apart from that number (#61). The lookup lives on the view
                // so the LLM seat's table cannot drift from this one (#494).
                match view.loyalty_ability_description(*object_id, *ability_index) {
                    Some(d) => format!("{}: {}{}", Self::perm_name(view, *object_id),
                        d, Self::targets_suffix(view, targets)),
                    None => format!("Activate loyalty ability {} on {}{}", ability_index,
                        Self::perm_name(view, *object_id), Self::targets_suffix(view, targets)),
                }
            }
            Action::ResolveChoice { choice } => {
                use mtg_engine::actions::ResolvedChoice;
                match choice {
                    ResolvedChoice::PayDecision(true) => "Pay".into(),
                    ResolvedChoice::PayDecision(false) => "Don't pay".into(),
                    ResolvedChoice::YesNoDecision(true) => "Yes".into(),
                    ResolvedChoice::YesNoDecision(false) => "No".into(),
                    ResolvedChoice::ChosenTarget(Some(t)) => {
                        match t {
                            mtg_engine::actions::Target::Object(id) => Self::perm_name(view, *id),
                            mtg_engine::actions::Target::Player(pid) => {
                                if *pid == view.you { "You".into() } else { "Opponent".into() }
                            }
                            mtg_engine::actions::Target::Illegal => unreachable!("Target::Illegal is substituted at resolution; it is never offered to a player"),
                        }
                    }
                    ResolvedChoice::ChosenTarget(None) => "Decline (do nothing)".into(),
                    ResolvedChoice::ChosenCard(id) => Self::perm_name(view, *id),
                    ResolvedChoice::ChosenIndex(_, ref label) => {
                        label.clone()
                    }
                    ResolvedChoice::ChosenOrder(order) => format!("Order: {}",
                        order.iter().map(ToString::to_string).collect::<Vec<_>>().join(" ")),
                    ResolvedChoice::ChosenSubset(ids) => {
                        let names: Vec<String> = ids.iter()
                            .map(|id| Self::perm_name(view, *id))
                            .collect();
                        format!("Pile A: [{}]", if names.is_empty() { "empty".into() } else { names.join(", ") })
                    }
                    ResolvedChoice::XFunding(response) => format!("Fund X = {}", response.x.unwrap_or_else(|| response.mana_total())),
                    ResolvedChoice::ChosenTargetSet(ts) => {
                        if ts.is_empty() {
                            "Target: (none)".into()
                        } else {
                            let names: Vec<String> = ts.iter().map(|t| match t {
                                mtg_engine::actions::Target::Object(id) => Self::perm_name(view, *id),
                                mtg_engine::actions::Target::Player(pid) =>
                                    if *pid == view.you { "You".into() } else { "Opponent".into() },
                                mtg_engine::actions::Target::Illegal => "(illegal)".into(),
                            }).collect();
                            format!("Target: {}", names.join(", "))
                        }
                    }
                    ResolvedChoice::ChosenObjectSet(ids) => {
                        if ids.is_empty() {
                            "Choose: (none)".into()
                        } else {
                            let names: Vec<String> = ids.iter()
                                .map(|id| Self::perm_name(view, *id))
                                .collect();
                            format!("Choose: [{}]", names.join(", "))
                        }
                    }
                    ResolvedChoice::ChosenExileSet(ids) => {
                        if ids.is_empty() {
                            "Exile: (none)".into()
                        } else {
                            let names: Vec<String> = ids.iter()
                                .map(|id| Self::perm_name(view, *id))
                                .collect();
                            format!("Exile: [{}]", names.join(", "))
                        }
                    }
                    ResolvedChoice::CancelCast => "Cancel cast".into(),
                }
            }
        }
    }

    // ── Input ──────────────────────────────────────────────────────

    /// Read a line of input. `redraw` repaints the frame this prompt sits in, and the
    /// prompt and everything typed so far are painted again on top of it.
    ///
    /// The TUI only ever drew when it was about to ask something, and
    /// nothing handled a resize, so after one the screen kept the frame
    /// drawn for the old width — hard-wrapped into nonsense by the terminal
    /// — until the next keystroke. At small sizes the prompt and its options
    /// were not visible at all, and the instinctive key to press is Enter,
    /// which at a priority prompt passes priority (issue #250).
    /// The column the middle panel's right border sits in, laid out exactly
    /// as [`render`](Self::render) lays it out. Content stops before it.
    ///
    /// Every prompt this CLI reads sits inside that panel, so this — not the
    /// terminal's right edge — is where a prompt and the echo of what is
    /// typed into it have to stop. At 100 columns the two are 2-3 columns
    /// apart, which was enough for the exile-cost hint to erase the frame
    /// border, and every character typed after it to erase the CARDS pane
    /// beside it (issue #320; #53 and #109 are the same overrun at the menu
    /// reader, which has had this bound for a while).
    /// The card search lives in the right panel, which `render` only draws
    /// at this width or more. One predicate, so what the hint line
    /// advertises and what the key actually does cannot disagree (#366).
    const CARD_SEARCH_MIN_COLS: usize = 100;

    fn card_search_fits() -> bool {
        Self::term_width() >= Self::CARD_SEARCH_MIN_COLS
    }

    fn middle_panel_edge() -> usize {
        Self::middle_panel_edge_at(Self::term_width())
    }

    /// Blank one row of the middle panel from `col` to the panel's right
    /// border, and no further. The bound every erase drawn inside the frame
    /// has, for the same reason every print inside it has one (#355).
    fn clear_panel_row(out: &mut impl Write, col: u16, row: u16) {
        clear_cols(out, col, row,
            Self::middle_panel_edge().saturating_sub(usize::from(col)));
    }

    fn term_width() -> usize {
        terminal::size().unwrap_or((100, 30)).0 as usize
    }

    /// A refusal in at most `rows` rows of `width` columns: wrapped where it
    /// fits; else on one row, shortened deliberately — the "(CR …)"
    /// citation dropped first, then the part before " — " cut in its
    /// middle so the instruction after it is kept whole (#1020).
    fn notice_rows(msg: &str, width: usize, rows: usize) -> Vec<String> {
        // Every row keeps the message's indent, and is measured in columns:
        // word_wrap counted characters (#1027 made it columns), and a typed wide character in a
        // quoted input would run a row past the border (#1020's review).
        let wrapped = Self::wrap_indented(msg, width);
        if wrapped.len() <= rows.max(1) && wrapped.iter().all(|l| str_cols(l) <= width && !l.trim().is_empty()) {
            return wrapped;
        }
        let mut short = msg.to_string();
        while let Some(at) = short.find(" (CR ") {
            match short[at..].find(')') {
                Some(end) => short.replace_range(at..at + end + 1, ""),
                None => break,
            }
        }
        if str_cols(&short) <= width {
            return vec![short];
        }
        match short.rfind(" — ") {
            Some(at) => vec![Self::elide_middle("", &short[..at], &short[at..], width)],
            None => vec![Self::clip_closed_or_cut(&short, width)],
        }
    }

    fn term_height() -> usize {
        terminal::size().unwrap_or((100, 30)).1 as usize
    }

    /// The least height of the prompt block: the rule and the question
    /// under it, any notice, and for a menu its `list_floor` of options, its paging marker
    /// (when the list does not fit whole), the hint and the input row — each
    /// at the height it wraps to.
    fn prompt_block_min_rows(message: Option<&str>, notice: Option<&str>,
                             actions: Option<&[MenuLabel]>, has_right: bool,
                             mid_w: usize, h: usize, reserve_below: usize) -> usize {
        let title_rows = Self::title_rows(message, notice, mid_w);
        // For a menu: one option, the paging marker and the hint, each
        // at the height it wraps to, and the input row. Both used to be
        // counted as one row; below ~180 columns the hint wraps to two,
        // and the input row then landed past the last row, where the
        // terminal clamped it onto the hint and erased it (#698).
        let menu_rows = actions.map_or(1, |labels| {
            let list = Self::menu_list_reservation(labels, mid_w, h);
            let hint_h = Self::menu_hint_lines(labels, has_right, title_rows + list + 1, mid_w, h).len();
            list + hint_h + 1
        });
        // A caller that draws its own question under the rule — the two
        // combat prompts, which append an eligible-creature list, its
        // marker and its hints — says how many rows that takes.
        // `actions.is_some()` cannot say it: those prompts pass no menu,
        // so the floor inferred here was one input row and the list they
        // went on to draw had no reservation at all (#352).
        title_rows + menu_rows.max(reserve_below)
    }

    /// The rows the prompt block's rule takes: one for the rule, whatever
    /// the heading says, plus the rows the question under it and any notice
    /// wrap to.
    fn title_rows(message: Option<&str>, notice: Option<&str>, mid_w: usize) -> usize {
        message.map_or(1, |msg| {
            let (_, detail) = Self::rule_title(msg, mid_w.saturating_sub(6));
            1 + detail.map_or(0, |d| Self::wrap_indented(&format!("  {d}"), mid_w).len())
        }) + notice.map_or(0, |n| Self::wrap_indented(&format!("  {n}"), mid_w).len())
    }

    /// The least rows a menu's options take: its floor at their wrapped
    /// height (at least the tallest row, since a page holds a row whole;
    /// counting the one option as one line put the input row on the
    /// hint's second line whenever the page's option wrapped, #775), and
    /// the paging marker when the menu does not fit in that floor.
    fn menu_list_reservation(labels: &[MenuLabel], mid_w: usize, h: usize) -> usize {
        let marker_h = Self::marker_lines(labels.len().saturating_sub(1), MENU_PAGE_KEYS, mid_w);
        let idx_w = labels.len().saturating_sub(1).to_string().chars().count();
        let heights: Vec<usize> = Self::wrap_menu_rows(labels, mid_w.saturating_sub(4 + idx_w))
            .iter().map(|r| r.len().max(1)).collect();
        let tallest = heights.iter().copied().max().unwrap_or(1);
        let floor = Self::list_floor(labels.len(), h).max(tallest);
        Self::list_reservation(&heights, floor, marker_h)
    }

    /// A menu's hint lines, folded to what a block whose other rows take
    /// `rest` leaves it on a pane `h` tall. See [`fit_hint`](Self::fit_hint).
    fn menu_hint_lines(labels: &[MenuLabel], has_right: bool, rest: usize,
                       mid_w: usize, h: usize) -> Vec<String> {
        Self::fit_hint(&Self::menu_hints(labels, has_right), mid_w, h, rest)
    }

    /// A prompt's hint, wrapped to `width`, and folded so that the block
    /// it sits in — whose other rows take `rest` — leaves the frame its
    /// `FRAME_KEPT_ROWS` on a pane `h` rows tall.
    ///
    /// The hint is the one part of a block that can give way: the rule, a
    /// row of the list, its marker and the input row are what the player
    /// is answering. Wrapped whole on a narrow pane it is five rows, and a
    /// block that tall was anchored over the "You:" status line and the
    /// HAND rule, which the frame says it never gives up (#960). Folded, it
    /// keeps its first lines, the keys a prompt is answered with, and its
    /// last kept line ends in "…" to say there is more. It always keeps one.
    fn fit_hint(hint: &str, width: usize, h: usize, rest: usize) -> Vec<String> {
        let mut lines = Self::wrap_indented(hint, width);
        let room = h.saturating_sub(FRAME_KEPT_ROWS + rest).max(1);
        if lines.len() > room {
            lines.truncate(room);
            if let Some(last) = lines.last_mut() {
                let mut cut = clip_cols(last.trim_end(), width.saturating_sub(1));
                cut.push('\u{2026}');
                *last = cut;
            }
        }
        lines
    }

    /// How much of a hand of `cards` (plus a mana row, if there is one)
    /// fits in `budget` rows: the cards shown, and whether the mana row is.
    /// A hand that does not fit gives up one card row to say how many are
    /// hidden; the mana row goes before any card does.
    fn fit_hand(cards: usize, has_mana: bool, budget: usize) -> (usize, bool) {
        let rows = cards.max(1) + usize::from(has_mana);
        if rows <= budget {
            return (cards, has_mana);
        }
        // Without the mana row, then with a marker row taking one card's place.
        if cards.max(1) <= budget {
            return (cards, false);
        }
        (budget.saturating_sub(1), false)
    }

    /// How many columns of text the middle panel holds at terminal width
    /// `w`, laid out exactly as [`render`](Self::render) lays it out.
    /// Anything drawn into that panel — a row, a prompt, the echo of what is
    /// typed into a prompt — has this much room and no more. Taking the
    /// width as an argument is what lets the widths that matter be stated
    /// without a terminal to measure.
    /// Which row the prompt block starts on: where the board ended, or far
    /// enough up the pane to fit `min_block` rows, whichever is higher.
    ///
    /// The block is anchored to the foot and drawn over the board, so a short
    /// pane scrolls the board off above rather than pushing the question off
    /// below (#260). Pulled out so the arithmetic is testable without a
    /// terminal, the way `menu_page_lines` is (#352).
    fn prompt_block_row(board_end: usize, h: usize, min_block: usize) -> usize {
        if h.saturating_sub(board_end) < min_block {
            h.saturating_sub(min_block)
        } else {
            board_end
        }
    }

    /// How many lines of a prompt's own list must survive the board above it,
    /// on a pane `h` rows tall.
    ///
    /// At least one whenever there is anything to list: `menu_page_lines`
    /// draws a row taller than its budget rather than skipping it, so one
    /// line of reservation is enough to put the first entry on the screen.
    /// None when there is nothing to list, so an empty prompt does not push
    /// the board off for a row it will not draw (#352). And an eighth of the
    /// pane when the list is that long: with exactly one, a tall board left
    /// the priority menu one row a page and a 25-target prompt 25 pages
    /// (#774).
    fn list_floor(n: usize, h: usize) -> usize {
        n.min((h / 8).max(1))
    }

    /// `list_floor` for a list whose rows wrap, in lines: at least the
    /// tallest row's height, since a page holds a row whole. Counted in
    /// entries, a page whose one row wrapped ran a line past its
    /// reservation, over the hints or the input row (#775).
    fn list_floor_lines(heights: &[usize], h: usize) -> usize {
        let floor = Self::list_floor(heights.len(), h);
        if floor == 0 { 0 } else { floor.max(heights.iter().copied().max().unwrap_or(1)) }
    }

    /// The readable name of the step the view is in.
    fn step_name(view: &GameView) -> &'static str {
        match view.step {
            Step::Untap => "Untap",
            Step::Upkeep => "Upkeep",
            Step::Draw => "Draw",
            Step::PrecombatMain => "Main Phase 1",
            Step::BeginCombat => "Begin Combat",
            Step::DeclareAttackers => "Declare Attackers",
            Step::DeclareBlockers => "Declare Blockers",
            // Two damage steps rendered identically with first strikers in
            // combat (issue #140, CR 510.4).
            Step::CombatDamage if view.first_strike_damage_step => "First-Strike Combat Damage",
            Step::CombatDamage => "Combat Damage",
            Step::EndCombat => "End Combat",
            Step::PostcombatMain => "Main Phase 2",
            Step::EndStep => "End Step",
            Step::Cleanup => "Cleanup (Discard to 7)",
        }
    }

    /// The turn/phase bar, without the pass-mode label that rides after it.
    ///
    /// The seat is named in the log's p0/p1 scheme — nothing else told a
    /// hotseat player which seat was being prompted, or (before the first
    /// keep/mulligan) who is on the play (#115).
    ///
    /// Built apart from the drawing so the widths that matter can be stated
    /// without a terminal to measure, the way `middle_panel_width_at` is
    /// (#350).
    /// The spells your side (`mine`) or the other has cast this turn.
    /// The opponent's status line: life, the mana floating in its pool,
    /// which the board's tapped lands do not say (#865), zones and spells
    /// cast this turn, in the widest form that fits `width` columns. The
    /// mana comes right after life. Six kinds floating ran the line to
    /// about 98 columns, and the panel's clip cut the counts with nothing
    /// saying so (#995's review): before anything is cut, the mana is
    /// written in letters ("2W 1U") and the gaps are narrowed, keeping
    /// every count and every kind. The caller clips only a line that fits
    /// in no form.
    fn opponent_stats(view: &GameView, width: usize) -> String {
        let opp_gy: usize = view.graveyards.iter()
            .filter(|(pid, _)| *pid != view.you)
            .map(|(_, cards)| cards.len()).sum();
        let opp_exile: usize = view.exile.iter()
            .filter(|c| c.owner != view.you).count();
        let opp_caret = if view.active_player == view.you { "  " } else { "▸ " };
        view.opponents.first().map(|opp| {
            let form = |letters: bool, gap: &str| {
                let pool = Self::pool_text(&opp.mana_pool, letters);
                let floating = if pool.is_empty() { String::new() } else { format!("{gap}mana {pool}") };
                format!("{}Opp: {}hp{floating}{gap}{}lib{gap}{}gy{gap}{}ex{gap}{}hand{gap}{}cast",
                    opp_caret, opp.life, opp.library_size, opp_gy, opp_exile, opp.hand_size,
                    Self::spells_cast_this_turn(view, false))
            };
            let forms = [form(false, "  "), form(true, "  "), form(true, " ")];
            forms.iter().find(|f| str_cols(f) <= width).unwrap_or(&forms[2]).clone()
        }).unwrap_or_default()
    }

    /// A mana pool's floating kinds: "Blue:2 Black:1", or in `letters`
    /// "2U 1B", the narrower form a status line falls back to (#995's review).
    fn pool_text(pool: &mtg_engine::types::ManaPool, letters: bool) -> String {
        pool.mana.iter()
            .filter(|(_, &v)| v > 0)
            .map(|(t, v)| if letters { format!("{v}{}", Self::mana_type_letter(*t)) } else { format!("{t:?}:{v}") })
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn mana_type_letter(t: mtg_engine::types::ManaType) -> char {
        use mtg_engine::types::ManaType;
        match t {
            ManaType::White => 'W', ManaType::Blue => 'U', ManaType::Black => 'B',
            ManaType::Red => 'R', ManaType::Green => 'G', ManaType::Colorless => 'C',
        }
    }

    /// Your "Mana:" row under the hand, in the widest form that fits
    /// `width` columns: the names, then the letters (#995's review).
    fn your_mana_row(pool: &mtg_engine::types::ManaPool, width: usize) -> String {
        let long = format!("  Mana: {}", Self::pool_text(pool, false));
        if str_cols(&long) <= width { long } else { format!("  Mana: {}", Self::pool_text(pool, true)) }
    }

    fn spells_cast_this_turn(view: &GameView, mine: bool) -> u32 {
        view.spells_cast_this_turn.iter()
            .filter(|(p, _)| (*p == view.you) == mine)
            .map(|(_, n)| n).sum()
    }

    /// The rule over the battlefield, `width` columns at most. It says when
    /// a creature has died this turn — what morbid reads, and nothing on
    /// the board shows it once the log has scrolled past the death (#832).
    /// The header row above is already full on turn 1, so it rides here.
    ///
    /// An effect in force for the rest of the turn on no one permanent rides
    /// here too, by its source's name — Moonmist's prevention was one LOG
    /// line that scrolled away (#953); the card is in its graveyard to read.
    fn battlefield_rule(view: &GameView, width: usize) -> String {
        // Fitted as a whole, as the page's band is (#993): cut from the end,
        // a second effect lost its tail with no count and the death after
        // it went entirely. The words shorten first, then every effect after
        // the first is counted, then they are only counted.
        let sources: Vec<&str> = view.turn_effects.iter()
            .map(|e| e.split_once(':').map_or(e.as_str(), |(source, _)| source))
            .collect();
        let died = view.creature_died_this_turn;
        let n = sources.len();
        let shape = |effects: Option<String>, death: &str| -> String {
            let facts: Vec<String> = effects.into_iter().chain(died.then(|| death.to_string())).collect();
            if facts.is_empty() { "─── BATTLEFIELD ".to_string() } else { format!("─── BATTLEFIELD ({}) ", facts.join("; ")) }
        };
        let full = {
            let mut facts: Vec<String> = sources.iter().map(|s| format!("{s} in force")).collect();
            if died { facts.push("a creature died".into()); }
            if let Some(last) = facts.last_mut() { last.push_str(" this turn"); }
            if facts.is_empty() { "─── BATTLEFIELD ".to_string() } else { format!("─── BATTLEFIELD ({}) ", facts.join("; ")) }
        };
        let tries = [
            full,
            shape((n > 0).then(|| format!("{} in force", sources.join(", "))), "a creature died"),
            shape((n > 1).then(|| format!("{} +{} in force", sources[0], n - 1))
                .or_else(|| (n == 1).then(|| format!("{} in force", sources[0]))), "died"),
            shape((n > 0).then(|| format!("{n} in force")), "died"),
        ];
        let label = tries.iter().find(|l| l.chars().count() <= width).unwrap_or(&tries[3]).clone();
        let line = format!("{label}{}", "─".repeat(width.saturating_sub(label.chars().count())));
        // Closed when the pane is narrower than the label (#781's review).
        Self::clip_closed_or_cut(&line, width)
    }

    fn status_text(view: &GameView, step_name: &str) -> String {
        let whose_turn = if view.active_player == view.you { "Your turn" } else { "Opponent's turn" };
        let on_play = if view.turn_number == 1 {
            if view.active_player == view.you { ", on the play" } else { ", on the draw" }
        } else {
            ""
        };
        format!(" Turn {} - {} | {} (you are p{}{})",
            view.turn_number, step_name, whose_turn, view.you.0, on_play)
    }

    /// The middle panel's left edge, measured now.
    ///
    /// The combat prompts used to cache this above the closure that repaints
    /// them, so every redraw after a resize — SIGWINCH's included, and the
    /// one that follows closing an info pane — painted the whole prompt block
    /// at the width it was *entered* at: after 70x20 -> 200x50 the list, the
    /// hints and the row being typed into all landed in the LOG pane, and it
    /// never recovered (#353). `render` re-measures on every draw; so does
    /// this now.
    fn middle_panel_col() -> u16 {
        Self::middle_panel_col_at(Self::term_width())
    }

    /// The middle panel's left edge at terminal width `w`, which is where
    /// `render_paged` puts `mid_col`. Stated as a function of the width, like
    /// `middle_panel_width_at`, so the geometry is checkable without a
    /// terminal.
    fn middle_panel_col_at(w: usize) -> u16 {
        u16::try_from(w / 5 + 1).unwrap_or(u16::MAX)
    }

    fn middle_panel_width_at(w: usize) -> usize {
        let has_right = w >= Self::CARD_SEARCH_MIN_COLS;
        let gutter_w = w / 5;
        let right_w = if has_right { gutter_w } else { 0 };
        w.saturating_sub(gutter_w + right_w + if has_right { 2 } else { 1 })
    }

    fn middle_panel_edge_at(w: usize) -> usize {
        w / 5 + 1 + Self::middle_panel_width_at(w)
    }

    /// The columns a prompt's label may take of `room`, leaving the echo
    /// at least `echo` of them (a third of the row on a narrow one). Clipped
    /// to the whole panel, the combat prompt's label filled it at 40
    /// columns and nothing typed was shown at all (#964).
    fn prompt_room(room: usize, echo: usize) -> usize {
        room.saturating_sub(echo.min(room / 3))
    }

    /// How many columns the echo of a typed answer may occupy, for a reader
    /// whose input starts at column `col` at terminal width `w`.
    ///
    /// The bound is the middle panel's right border, never the terminal's.
    /// They differ by the right gutter plus the borders — 21 columns at 150 —
    /// so a row that stopped at the terminal's edge had already printed
    /// through the frame and over the CARDS pane (#320 for the prompt row,
    /// #591 for the y/n dialog's echo, which was the last reader in the file
    /// still measuring against `terminal::size`). It is also what the row is
    /// allowed to *erase*: `repaint_input_line` blanks exactly the columns it
    /// paints, which is #355's rule.
    ///
    /// Taking the width as an argument is what lets the three readers agree
    /// and lets the agreement be checked without a terminal to measure.
    fn echo_cap_at(w: usize, col: u16) -> usize {
        Self::middle_panel_edge_at(w).saturating_sub(usize::from(col) + 1)
    }

    fn read_line_redrawing(prompt: &str, redraw: &dyn Fn()) -> String {
        Self::read_line_live(prompt, redraw, None)
    }

    /// `read_line_redrawing`, calling `on_edit` with the line as typed after
    /// every change to it (and once before the first key), so a prompt can
    /// say what the value being typed would do before Enter commits it — the
    /// X prompt's plan (#845). `on_edit` paints elsewhere in the panel; the
    /// reader puts the cursor back on its own row after it.
    fn read_line_live(prompt: &str, redraw: &dyn Fn(), on_edit: Option<&dyn Fn(&str)>) -> String {
        loop {
            let line = Self::read_line_redrawing_raw(prompt, redraw, on_edit);
            if !is_concede_word(&line) {
                NOTICE_HELD.with(|h| h.set(false));
                return line;
            }
            // The screen's last refusal is not about this word: it is
            // repainted without it before the question, and stays away
            // after a "no" until the screen reads its next line (#1019).
            NOTICE_HELD.with(|h| h.set(true));
            redraw();
            // Declined: the screen asks its question again, as it was.
            Self::concede_if_confirmed(Some(redraw));
            redraw();
        }
    }

    /// `concede`, typed at any prompt, confirmed (#676). A yes unwinds out of
    /// whatever screen is asking — its answer is never given — to
    /// `answer_or_concede`, which returns `Action::Concede` in its place: a
    /// concede typed at the mulligan must not keep the hand first.
    ///
    /// `redraw` repaints the screen the word was typed at, for a resize
    /// while the question is up; None where that screen has none.
    fn concede_if_confirmed(redraw: Option<&dyn Fn()>) {
        // In the prompt panel, under the line that was typed — not at
        // column 0, over the LOG pane, where the reader's newline leaves
        // the cursor. The menu's own Concede row does the same.
        let row = cursor::position().map_or(24, |(_, r)| r);
        let _ = execute!(stdout(), cursor::MoveTo(Self::middle_panel_col(), row));
        if Self::confirm_yn("  Are you sure you want to concede? (y/n)> ", redraw) {
            std::panic::resume_unwind(Box::new(ConcedeRequested));
        }
    }

    fn read_line_redrawing_raw(prompt: &str, redraw: &dyn Fn(), on_edit: Option<&dyn Fn(&str)>) -> String {
        // ONE reader for the terminal, always. This used to be a cooked-mode
        // io::stdin() read while every menu prompt reads crossterm events in
        // raw mode; two buffered readers over one fd desynchronize, and a
        // stale newline sitting in stdin's BufReader answered the
        // declare-blockers prompt as an empty line — a full 12-pair block
        // declaration became "declared no blockers" in a game-deciding
        // combat (issue #91; the concede prompt ate keystrokes across the
        // same boundary in #42). Reading key events in raw mode, like every
        // other prompt, removes the second reader outright. Leaves the
        // terminal cooked, as the old read did.
        let mut out = stdout();
        // Clipped to the panel it is drawn in, like every other row of it —
        // the caller has already put the cursor at the panel's content
        // column, which is what `mid_print` and the picker's own `clip`
        // assume too. This row was handed straight to `Print`, so a hint 3
        // columns wider than the panel drew over the frame's own border, and
        // then over the CARDS pane beside it (issue #320).
        // Cut closed, like the board's rows: "(0-5, c = cancel the
        // activation, or conce" left its parenthesis open (#781's review).
        let shown = Self::clip_closed_or_cut(prompt,
            Self::prompt_room(Self::middle_panel_width_at(Self::term_width()), LINE_ECHO_ROOM));
        let _ = execute!(out, Print(&shown));
        let _ = out.flush();
        tui_raw_on();
        // Same paste hardening as the menu reader (#50): a multi-line paste
        // must not submit on its embedded newlines.
        let _ = execute!(out, event::EnableBracketedPaste);
        // Pending type-ahead is dropped — the cooked read's mode switch did
        // this by accident, #71 does it on purpose: a keystroke must never
        // answer a prompt the player has not been shown.
        drain_type_ahead();
        // The echo stops at the terminal's right edge minus one: an
        // unbounded echo let a 5000-character paste wrap across the whole
        // pane and scroll the frame away (issue #109; same cap idea as the
        // menu reader's, #53). Input beyond the cap still lands in `buf`;
        // the echo shows its end (#964).
        let (mut start_col, mut start_row) = cursor::position().unwrap_or((0, 0));
        let mut echo_cap = Self::echo_cap_at(Self::term_width(), start_col);
        let mut buf = String::new();
        if let Some(f) = on_edit {
            f(&buf);
            let _ = execute!(out, cursor::MoveTo(start_col, start_row));
            let _ = out.flush();
        }
        loop {
            let Some(ev) = read_event_guarded() else { continue };
            if let Event::Resize(w, _) = ev {
                // Repaint the frame at the new size, then this prompt and
                // whatever has been typed into it.
                redraw();
                // The panel is a different width now, so the prompt is
                // re-clipped to the new one rather than to the old.
                let reshown = Self::clip_closed_or_cut(prompt,
                    Self::prompt_room(Self::middle_panel_width_at(w as usize), LINE_ECHO_ROOM));
                let _ = execute!(out, Print(&reshown));
                let _ = out.flush();
                (start_col, start_row) = cursor::position().unwrap_or((start_col, start_row));
                echo_cap = Self::echo_cap_at(w as usize, start_col);
                if let Some(f) = on_edit { f(&buf); }
                repaint_input_line(&mut out, start_col, start_row, &buf, echo_cap);
                continue;
            }
            if let Event::Paste(pasted) = &ev {
                let first = pasted.split(['\r', '\n']).next().unwrap_or("");
                buf.push_str(first);
                if let Some(f) = on_edit { f(&buf); }
                repaint_input_line(&mut out, start_col, start_row, &buf, echo_cap);
                continue;
            }
            let Event::Key(KeyEvent { code, modifiers, .. }) = ev else { continue };
            match code {
                KeyCode::Enter => break,
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    quit_at_prompt();
                }
                // Typing, editing (Ctrl-U kills the line, #79), and the
                // unbound keys that separate rather than vanish (#51, #322)
                // — one definition, shared with the menu reader.
                _ => {
                    if edit_line(&mut buf, code, modifiers) {
                        if let Some(f) = on_edit { f(&buf); }
                        repaint_input_line(&mut out, start_col, start_row, &buf, echo_cap);
                    }
                }
            }
        }
        let _ = execute!(out, event::DisableBracketedPaste, Print("\r\n"));
        tui_raw_off();
        buf.trim().to_string()
    }


    /// A y/n confirmation that answers on a single keypress: `y` confirms,
    /// `n` or Esc declines, anything else visibly re-prompts. Runs in raw
    /// mode with explicit echo, so a stray keystroke can never sit
    /// invisibly in a line buffer (issue #42).
    ///
    /// `redraw` repaints the screen the question was asked over. On a resize
    /// the frame behind the question is repainted at the new size and the
    /// question asked again under its input row; repainting the echo alone
    /// left the old frame hard-wrapped by the terminal for as long as the
    /// question was up (#779).
    fn confirm_yn(prompt: &str, redraw: Option<&dyn Fn()>) -> bool {
        let mut out = stdout();
        // Remember where the prompt starts: a rejected key redraws THIS row
        // in place. The old reprompt printed a fresh row per junk key,
        // eating the LOG panel one row at a time (issue #125).
        let (mut px, mut py) = cursor::position().unwrap_or((0, 20));
        let first = Self::fit_yn_question(prompt,
            Self::prompt_room(Self::middle_panel_edge().saturating_sub(usize::from(px)), YN_ECHO_ROOM));
        let _ = execute!(out, Print(&first));
        let _ = out.flush();
        let was_raw = terminal::is_raw_mode_enabled().unwrap_or(false);
        tui_raw_on();
        // A confirmation is by definition a question the player has not been
        // shown yet, so it drains unconditionally rather than on a change of
        // identity: this is the one reader in the file that had neither, so
        // a `y` already queued when Concede was picked answered a dialog
        // that was never drawn — `4` ⏎ `y` ⏎ in one burst ended the game
        // with the "Are you sure?" row never on screen (issue #361). That is
        // the accident the dialog exists to prevent, and the stronger form
        // of #249's rule that the keystroke ending the game cannot be one
        // the player has not finished choosing.
        drain_type_ahead();
        // Line-buffered, like every other prompt in this program. Reading a
        // single key meant the first 'y' ANYWHERE in what the player was
        // typing ended the game: "maybe" conceded on its third character,
        // with no Enter, while they were still typing (issue #249). The
        // answer is short, but "the keystroke that ends the game" cannot be
        // one the player has not finished choosing.
        let mut echo_col = px + u16::try_from(str_cols(&first)).unwrap_or(0);
        // The panel's border, like the other two readers — this was the
        // terminal's width, so everything typed past column 118 of a 150-column
        // terminal printed straight through the frame and over the CARDS pane,
        // and the erase that precedes each repaint blanked the same columns
        // (#591). Re-derived on a resize, because the panel is a different
        // width afterwards and a cap measured once is a cap measured at the old
        // size (#353's mistake, in the small).
        let mut echo_cap = Self::echo_cap_at(Self::term_width(), echo_col);
        let mut buf = String::new();
        let answer = loop {
            let ev = match read_event_guarded() {
                Some(ev) => ev,
                None => continue,
            };
            if let Event::Resize(w, h) = ev {
                if let Some(redraw) = redraw {
                    redraw();
                    // The question goes under the frame's input row, where
                    // it was asked.
                    let row = cursor::position().map_or(py, |(_, r)| r);
                    py = (row + 1).min(h.saturating_sub(1));
                    px = Self::middle_panel_col();
                    let shown = Self::fit_yn_question(prompt,
                        Self::prompt_room(Self::middle_panel_edge_at(w as usize).saturating_sub(usize::from(px)), YN_ECHO_ROOM));
                    Self::clear_panel_row(&mut out, px, py);
                    let _ = execute!(out, cursor::MoveTo(px, py), Print(&shown));
                    echo_col = px + u16::try_from(str_cols(&shown)).unwrap_or(0);
                } else {
                    // A screen with no redraw to give (the card browser):
                    // the question alone, at the top of a cleared screen,
                    // rather than over a frame the terminal hard-wrapped.
                    // The screen is drawn again once it is answered.
                    clear_frame(&mut out);
                    let shown = Self::fit_yn_question(prompt.trim_start(),
                        Self::prompt_room((w as usize).saturating_sub(1), YN_ECHO_ROOM));
                    (px, py) = (0, 0);
                    let _ = execute!(out, cursor::MoveTo(0, 0), Print(&shown));
                    echo_col = u16::try_from(str_cols(&shown)).unwrap_or(0);
                }
                echo_cap = Self::echo_cap_at(w as usize, echo_col);
                repaint_input_line(&mut out, echo_col, py, &buf, echo_cap);
                continue;
            }
            let Event::Key(KeyEvent { code, modifiers, .. }) = ev else {
                continue;
            };
            match code {
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    quit_at_prompt();
                }
                // Escape is "no" on its own — it is not text, so it needs no
                // Enter.
                KeyCode::Esc => break false,
                KeyCode::Backspace => {
                    buf.pop();
                    repaint_input_line(&mut out, echo_col, py, &buf, echo_cap);
                }
                KeyCode::Char('u') if modifiers.contains(KeyModifiers::CONTROL) => {
                    buf.clear();
                    repaint_input_line(&mut out, echo_col, py, &buf, echo_cap);
                }
                KeyCode::Char(c) if !modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                    buf.push(c);
                    repaint_input_line(&mut out, echo_col, py, &buf, echo_cap);
                }
                KeyCode::Enter => {
                    match buf.trim().to_lowercase().as_str() {
                        "y" | "yes" => break true,
                        "n" | "no" | "" => break false,
                        _ => {
                            let indent: String = prompt.chars()
                                .take_while(|c| c.is_whitespace()).collect();
                            let msg = format!("{indent}Please answer y or n. {}",
                                prompt.trim_start());
                            // "…concede? (y/n" at 80 columns (#781's review).
                            let clipped = Self::fit_yn_question(&msg,
                                Self::prompt_room(Self::middle_panel_edge().saturating_sub(usize::from(px)), YN_ECHO_ROOM));
                            Self::clear_panel_row(&mut stdout(), px, py);
                            let _ = execute!(stdout(), cursor::MoveTo(px, py), Print(&clipped));
                            let _ = stdout().flush();
                            // What is typed next goes after the reprompt's
                            // hint, not after the shorter question it
                            // replaced: from there the echo's erase wiped
                            // "… (y/n)> " at the first key (#963's review).
                            echo_col = px + u16::try_from(str_cols(&clipped)).unwrap_or(0);
                            echo_cap = Self::echo_cap_at(Self::term_width(), echo_col);
                            buf.clear();
                        }
                    }
                }
                _ => {}
            }
        };
        if !was_raw {
            tui_raw_off();
        }
        let _ = execute!(stdout(), Print("\r\n"));
        answer
    }

    /// Read a line of input, but detect '/' immediately (without Enter)
    /// to trigger card search. Returns None if '/' was pressed first.
    /// The action-menu reader. `redraw` repaints the menu when the terminal
    /// is resized (issue #250 — see
    /// [`read_line_redrawing`](Self::read_line_redrawing)).
    fn read_line_with_search_redrawing(col: u16, redraw: &dyn Fn()) -> Option<String> {
        loop {
            let line = Self::read_line_with_search_redrawing_raw(col, redraw);
            if !line.as_deref().is_some_and(is_concede_word) {
                NOTICE_HELD.with(|h| h.set(false));
                return line;
            }
            // The same word as at every other prompt (#676); declined, the
            // menu is drawn again and asks again. Its last refusal is
            // repainted away first (#1019).
            NOTICE_HELD.with(|h| h.set(true));
            redraw();
            Self::concede_if_confirmed(Some(redraw));
            redraw();
        }
    }

    fn read_line_with_search_redrawing_raw(_col: u16, redraw: &dyn Fn()) -> Option<String> {
        // Prompt "> " is already printed by render.
        let mut out = stdout();
        tui_raw_on();
        let mut buf = String::new();

        // The line is repainted from `buf` (see `repaint_input_line`), so
        // there is no parallel echo model to drift from it (#281).
        let (mut start_col, mut start_row) = cursor::position().unwrap_or((0, 0));
        // The echo stops at the middle panel's right border: an unbounded echo
        // let one long pasted line wrap over the card panel and scroll the
        // whole UI away (#53). Input beyond the cap still lands in `buf`, and
        // the echo shows its end (#964). This used to re-derive the panel's geometry from
        // the terminal width by hand, a second copy of
        // `middle_panel_width_at`, and then measure from the prompt's length
        // rather than from where the cursor actually is.
        let mut echo_cap = Self::echo_cap_at(Self::term_width(), start_col);

        // Bracketed paste, enabled only for this raw-mode read: without it a
        // multi-line paste arrives as N keystroke sequences whose embedded
        // newlines SUBMIT — one stray paste answered thirty prompts, made
        // cleanup discards for both seats, and advanced eleven turns (#50).
        // With it the terminal delivers the paste as one event, the first
        // line lands in the buffer, and nothing submits until a real Enter.
        let _ = execute!(out, event::EnableBracketedPaste);

        // An event peeked for the `rr` chord that turned out not to be the
        // second `r` is handled here rather than dropped: consuming it
        // destroyed whatever the player typed next, Enter included, inside a
        // 300 ms window (issue #284).
        let mut pending: Option<Event> = None;
        let result = loop {
            let ev = match pending.take() {
                Some(ev) => ev,
                None => match read_event_guarded() {
                    Some(ev) => ev,
                    None => continue,
                },
            };
            if let Event::Resize(w, _) = ev {
                redraw();
                (start_col, start_row) = cursor::position().unwrap_or((start_col, start_row));
                // The panel is a different width now, so the echo is bounded
                // by the new border rather than the old one (#353).
                echo_cap = Self::echo_cap_at(w as usize, start_col);
                repaint_input_line(&mut out, start_col, start_row, &buf, echo_cap);
                continue;
            }
            if let Event::Paste(pasted) = &ev {
                let first = pasted.split(['\r', '\n']).next().unwrap_or("");
                buf.push_str(first);
                repaint_input_line(&mut out, start_col, start_row, &buf, echo_cap);
                continue;
            }
            if let Event::Key(KeyEvent { code, modifiers, .. }) = ev {
                match code {
                    KeyCode::Char('/') if buf.is_empty() && !modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                        break None; // trigger card search
                    }
                    KeyCode::Char('r') if buf.is_empty() && is_plain_char(&ev, 'r') => {
                        // Wait briefly for a second 'r' to trigger hot reload.
                        // Anything else that arrives in the window is put
                        // back for the next turn of the loop, not eaten.
                        if event::poll(std::time::Duration::from_millis(300)).unwrap_or(false) {
                            match read_event_guarded() {
                                // The second key is held to the first's
                                // guard: `r` then Ctrl-R or Alt-r, an
                                // unbound chord everywhere else, ended the
                                // game as a hot reload (#1051).
                                Some(second) if is_plain_char(&second, 'r') => {
                                    HOT_RELOAD_REQUESTED.store(true, std::sync::atomic::Ordering::SeqCst);
                                    tui_raw_off();
                                    break Some("__hot_reload__".into());
                                }
                                other => pending = other,
                            }
                        }
                        // Single 'r' — treat as normal input.
                        buf.push('r');
                        repaint_input_line(&mut out, start_col, start_row, &buf, echo_cap);
                    }
                    KeyCode::Enter => {
                        // Trimmed, like the other reader's line: a separator
                        // key pressed after the number (#322) must not turn
                        // "0" into a refused "0 ".
                        break Some(buf.trim().to_string());
                    }
                    KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                        quit_at_prompt();
                    }
                    // Typing; Ctrl-U to kill the line — the standard readline
                    // binding and the documented recovery from a garbled
                    // prompt (issue #79); and every unbound key as a
                    // separator, never typed (#51) and never silently
                    // dropped between two digits (#322). See `edit_line`.
                    _ => {
                        if edit_line(&mut buf, code, modifiers) {
                            repaint_input_line(&mut out, start_col, start_row, &buf, echo_cap);
                        }
                    }
                }
            }
        };


        let _ = execute!(stdout(), event::DisableBracketedPaste);
        tui_raw_off();
        result
    }

    /// The battlefield mark for a live regeneration shield: `" [R]"`, or
    /// `" [Rx2]"` when more than one is waiting. Empty when there is none.
    ///
    /// One function, so the board row and the inspector row cannot drift
    /// (issue #468).
    fn regen_marker(perm: &PermanentView) -> String {
        match perm.regeneration_shields {
            0 => String::new(),
            1 => " [R]".to_string(),
            n => format!(" [Rx{n}]"),
        }
    }

    /// One row of the inspector: a section heading, or a numbered permanent.
    ///
    /// The rows are built before they are drawn so the page can be measured
    /// in the lines they take, the way the other viewers are. The number a
    /// row carries is its index in `all_perms`, not its position on the page,
    /// so it means the same thing whichever page is showing.
    fn inspect_row(perm: &PermanentView, idx: usize, view_you: mtg_engine::ids::PlayerId) -> String {
        let pt = match (perm.effective_power, perm.effective_toughness) {
            (Some(p), Some(t)) => format!(" {p}/{t}"),
            _ => String::new(),
        };
        let flags = format!("{}{}{}{}{}",
            Self::identity_marks(perm),
            Self::owner_mark(perm, view_you),
            if perm.tapped { " [T]" } else { "" },
            if perm.affected_by_summoning_sickness { " [S]" } else { "" },
            Self::regen_marker(perm));
        let loyalty = if perm.card_types.contains(&CardType::Planeswalker) {
            let l = perm.counters.get(&mtg_engine::types::CounterType::Loyalty)
                .copied().unwrap_or(0);
            format!(" [{l} loyalty]")
        } else { String::new() };
        // The object id, in the form the target choosers and the ordering
        // screen print it. Without it this was the one pane that addressed a
        // permanent by a number of its own and could not say which permanent
        // that number was: three same-named rows, and the only way to find
        // out was to open all three detail pages, which is where `ID: #N`
        // was all along (#556).
        format!("  {idx:>2}: {}{}{}{} (#{})", perm.name, pt, loyalty, flags, perm.object_id.0)
    }

    /// The permanents the inspector numbers, yours first: the order the
    /// indices on its rows and the index its detail page takes both mean.
    fn inspect_permanents(view: &GameView) -> Vec<&PermanentView> {
        let mut perms: Vec<&PermanentView> = view.battlefield.iter()
            .filter(|p| p.controller == view.you).collect();
        perms.extend(view.battlefield.iter().filter(|p| p.controller != view.you));
        perms
    }

    /// The inspector's rows: the two section headings and one row per
    /// permanent, `(bold, text)`.
    ///
    /// Built as a list so the page can be measured in the lines they take.
    /// The viewer used to print straight down with no clamp and no pager at
    /// all, so once the board was taller than the pane the terminal threw
    /// away the top — the title, the "Your permanents:" heading and your own
    /// half of the board, since the opponent's rows are printed last (#364).
    fn inspect_rows(view: &GameView) -> Vec<(bool, String)> {
        let your_n = view.battlefield.iter().filter(|p| p.controller == view.you).count();
        let perms = Self::inspect_permanents(view);
        let mut rows: Vec<(bool, String)> = vec![(true, " Your permanents:".to_string())];
        for (i, perm) in perms.iter().enumerate().take(your_n) {
            rows.push((false, Self::inspect_row(perm, i, view.you)));
        }
        rows.push((true, String::new()));
        rows.push((true, " Opponent's permanents:".to_string()));
        for (i, perm) in perms.iter().enumerate().skip(your_n) {
            rows.push((false, Self::inspect_row(perm, i, view.you)));
        }
        rows
    }

    /// Paint one page of the battlefield inspector: heading, a blank row, the
    /// permanent rows, then the footer. Wraps its own writer for the same
    /// reason `paint_paged_page` does (#470).
    fn paint_inspect_page(out: &mut impl Write, heading: &str, rows: &[(bool, String)], footer: &str, w: usize) {
        let out = &mut CrlfWriter::new(out);
        Self::paint_pager_heading(out, heading, w);

        for (bold, text) in rows {
            // Wrapped here, at a word, not by the terminal (#963).
            for (n, row) in Self::pager_rows(text, w).into_iter().enumerate() {
                if *bold {
                    let _ = execute!(out, SetAttribute(Attribute::Bold),
                        Print(format!("{row}\n")), SetAttribute(Attribute::Reset));
                } else {
                    // The index is bold, the rest is not, as before; a
                    // continuation row has no index.
                    let (idx, tail) = if n == 0 { row.split_at(row.find(':').unwrap_or(0)) } else { ("", row.as_str()) };
                    let _ = execute!(out,
                        SetAttribute(Attribute::Bold), Print(idx),
                        SetAttribute(Attribute::Reset), Print(format!("{tail}\n")));
                }
            }
        }

        let _ = execute!(out, Print(Self::pager_footer(footer, w)));
    }

    /// The inspector's detail page for one permanent, a line per fact and
    /// unwrapped: its colour (`None` for plain) and its text. The page
    /// wraps and pages them at the size it is painted at (#962); printed
    /// straight down, a long line was split mid-word by the terminal and
    /// a short pane scrolled the name and type off the top.
    fn permanent_detail_lines(view: &GameView, perm: &PermanentView) -> Vec<(Option<Color>, String)> {
        let mut d: Vec<(Option<Color>, String)> = Vec::new();

        // CR 205.1: the type line is supertypes, types AND
        // subtypes, and the subtypes are the live ones — the
        // printed ones plus anything an effect granted. Every "as
        // long as ... is a Human" card in the set turns on a fact
        // this page used to refuse to state (issue #297), and
        // "Legendary" — the word that arms the legend rule — was
        // printed nowhere in the game (issue #333).
        let type_line = mtg_engine::types::type_line(
            &perm.supertypes, &perm.card_types, &perm.subtypes);
        d.push((None, format!("  Type: {type_line}")));

        // Whether it is a token, which decides what can be done
        // with it once it dies: CR 111.7 makes a token that
        // leaves the battlefield cease to exist, so no recursion
        // in the set can get it back and a graveyard count that
        // includes it is wrong. The board row has said `[tok]`
        // since #331/#334 and the detail page — the screen a
        // player checks a permanent's characteristics on — did
        // not, so a 1/1 Spirit token and a 1/1 Spirit card read
        // identically here (issue #534).
        if perm.is_token {
            d.push((None, "  Token: true".to_string()));
        }
        // A copy (CR 707.2), which the board row marks `[copy]` (#557) and
        // the page's inspector says; this page did not (#727).
        if perm.is_copy {
            d.push((None, "  Copy: true".to_string()));
        }
        // The card a Nevermore named as it entered — the permanent's whole
        // identity. The board row says `[names: X]` and can be cut at the
        // pane's edge; this page, where a person goes to read the rest,
        // never said it (#727).
        if let Some(n) = &perm.named_card {
            d.push((None, format!("  Named card: {n}")));
        }

        // Color (CR 105.2). Intimidate (CR 702.13b) is decided
        // entirely by it and no pane printed it: for most
        // permanents a player could infer it from the mana cost
        // in the CARDS panel, and for a face with no mana cost —
        // a transformed DFC, whose color CR 204.2 states with an
        // indicator — from nothing at all. A defender facing a
        // Gatstaf Howler could only learn it was green by
        // reading back which of their own creatures the engine
        // had already allowed to block it (issue #357).
        // "Colorless" is printed as the answer it is, not left
        // blank: it is what makes a Galvanic Juggernaut
        // blockable by artifact creatures alone (CR 105.2c).
        d.push((None, format!("  Color: {}",
            mtg_engine::types::colors_line(&perm.colors))));


        // The permanent's live keywords and protections, which
        // the view has always computed and no pane ever printed:
        // a flying token rendered as a ground creature and a
        // creature that had lost defender still read "Defender"
        // (issues #243, #297).
        let mut abilities: Vec<String> =
            perm.keywords.iter().copied().map(keyword_title).collect();
        abilities.extend(perm.protections.iter().cloned());
        if !abilities.is_empty() {
            d.push((None, format!("  Keywords: {}", abilities.join(", "))));
        }
        // What it may not do, or must, on a line of its own: these are not
        // keywords, and the page answers one question per line. The row and
        // the combat list have no room for a second label and put them in
        // the same parenthesis (issue #504).
        if !perm.restrictions.is_empty() {
            d.push((None, format!("  Restrictions: {}",
                perm.restrictions.join(", "))));
        }

        // What the card says, from the face that is up. This
        // used to print the object's own fields, which are the
        // FRONT face's for a transformed DFC (issue #240), the
        // `Some(0)` sentinel for a `*/*` creature (#267), and —
        // before Tree of Redemption's exchange became a layer-7b
        // effect — whatever an effect had written over them
        // (#302). "Printed", because that is the question this
        // line answers; everything else is on the next one.
        if perm.star_pt {
            d.push((None, "  Printed P/T: */*".to_string()));
        } else if let (Some(p), Some(t)) = (perm.printed_power, perm.printed_toughness) {
            d.push((None, format!("  Printed P/T: {p}/{t}")));
        }
        if let (Some(p), Some(t)) = (perm.effective_power, perm.effective_toughness) {
            d.push((None, format!("  Effective P/T: {p}/{t}")));
        }
        if perm.damage_marked > 0 {
            d.push((None, format!("  Damage marked: {}", perm.damage_marked)));
        }
        // What on the battlefield has dealt it damage this turn, marked or
        // since regenerated away: Abattoir Ghoul's trigger reads it for the
        // rest of the turn (#932). A creature's, as the LLM board says it:
        // damage to a planeswalker is recorded too, and nothing reads it.
        let creature = perm.card_types.contains(&CardType::Creature);
        let from: Vec<String> = perm.damaged_by.iter().filter(|_| creature)
            .filter_map(|id| view.battlefield.iter().find(|p| p.object_id == *id))
            .map(|p| format!("{} (#{})", p.name, p.object_id.0)).collect();
        if !from.is_empty() {
            d.push((None, format!("  Damaged this turn by: {}", from.join(" and "))));
        }
        // Homicidal Brute's end step reads the attack, and a spent
        // once-each-turn ability is a row the menu stopped offering (#954).
        // Still attacking says so below, as the LLM board and the page do.
        if perm.attacked_this_turn && perm.attacking.is_none() {
            d.push((None, "  Attacked this turn: true".to_string()));
        }
        if perm.once_per_turn_used {
            d.push((None, "  Once-per-turn ability used this turn: true".to_string()));
        }
        if perm.card_types.contains(&CardType::Planeswalker) {
            let l = perm.counters.get(&mtg_engine::types::CounterType::Loyalty)
                .copied().unwrap_or(0);
            d.push((None, format!("  Loyalty: {l}")));
        }
        // Counters are public information (CR 122.3) and this
        // page is where a player checks them (issue #82).
        let counters = Self::counters_suffix(&perm.counters);
        if !counters.is_empty() {
            d.push((None, format!("  Counters:{counters}")));
        }

        let controller = if perm.controller == view.you { "You" } else { "Opponent" };
        d.push((None, format!("  Controller: {controller}")));
        // Only when it differs: whose it goes back to when a control effect
        // ends, and whose graveyard it goes to (#740).
        if perm.owner != perm.controller {
            let owner = if perm.owner == view.you { "You" } else { "Opponent" };
            d.push((None, format!("  Owner: {owner}")));
        }
        d.push((None, format!("  Tapped: {}", perm.tapped)));
        // The page that lists everything else about a permanent
        // was silent about a live shield (issue #468).
        if perm.regeneration_shields > 0 {
            d.push((None, format!("  Regeneration shields: {}",
                perm.regeneration_shields)));
        }
        if perm.affected_by_summoning_sickness {
            d.push((None, "  Summoning sick: true".to_string()));
        }
        d.push((None, format!("  ID: #{}", perm.object_id.0)));

        // Combat role (CR 506.3a, 509.1a). The page used to say
        // only "Tapped: true", which is what a creature tapped
        // for mana says too (issue #245).
        let named = |id: mtg_engine::ids::ObjectId| -> String {
            view.battlefield.iter().find(|p| p.object_id == id)
                .map_or_else(|| format!("#{}", id.0), |p| format!("{} (#{})", p.name, id.0))
        };
        match &perm.attacking {
            Some(mtg_engine::view::AttackTarget::Player(p)) => {
                let who = if *p == view.you { "you" } else { "your opponent" };
                d.push((None, format!("  Attacking: {who}")));
            }
            Some(mtg_engine::view::AttackTarget::Planeswalker(w)) => {
                d.push((None, format!("  Attacking: {}", named(*w))));
            }
            Some(mtg_engine::view::AttackTarget::Nothing) => {
                d.push((None, "  Attacking: nothing, its planeswalker has left combat; it deals no combat damage unblocked".to_string()));
            }
            None => {}
        }
        if !perm.blocking.is_empty() {
            let names: Vec<String> = perm.blocking.iter().map(|&a| named(a)).collect();
            d.push((None, format!("  Blocking: {}", names.join(", "))));
        } else if perm.is_blocking {
            // CR 510.1d: a blocking creature whose attacker has left combat
            // blocks nothing and deals no combat damage (#983).
            d.push((None, "  Blocking: nothing, its attacker has left combat; it deals no combat damage".to_string()));
        }
        if !perm.blocked_by.is_empty() {
            let names: Vec<String> = perm.blocked_by.iter().map(|&b| named(b)).collect();
            d.push((None, format!("  Blocked by: {}", names.join(", "))));
        } else if perm.blocked {
            // CR 509.1h: still blocked with every blocker gone (#725).
            d.push((None, "  Blocked: its blockers have left combat; it deals no combat damage unless it has trample".to_string()));
        }

        // Attachments, by what they are: an Aura enchants
        // (CR 303.4), an Equipment equips (CR 301.5c) — the one
        // label for both called a Pike an enchantment (#83).
        let (auras, equipment): (Vec<&PermanentView>, Vec<&PermanentView>) =
            view.battlefield.iter()
                .filter(|p| p.attached_to == Some(perm.object_id))
                .partition(|p| p.card_types.contains(&CardType::Enchantment));
        if !auras.is_empty() {
            let names: Vec<&str> = auras.iter().map(|a| a.name.as_str()).collect();
            d.push((None, format!("  Enchanted by: {}", names.join(", "))));
        }
        if !equipment.is_empty() {
            let names: Vec<&str> = equipment.iter().map(|a| a.name.as_str()).collect();
            d.push((None, format!("  Equipped with: {}", names.join(", "))));
        }

        if let Some(att) = perm.attached_to {
            let att_name = view.battlefield.iter()
                .find(|p| p.object_id == att)
                .map_or("?", |p| p.name.as_str());
            d.push((None, format!("  Attached to: {att_name}")));
        }
        // A Curse names its player (CR 702.5d) — issue #81.
        if let Some(p) = perm.attached_to_player {
            let who = if p == view.you { "You" } else { "Opponent" };
            d.push((None, format!("  Enchanting: {who}")));
        }

        // Show the oracle text of the face that is up. Looking
        // it up by `card_id` gave the FRONT card's text, so a
        // transformed Cloistered Youth was headed "Unholy Fiend"
        // and then described as a Cloistered Youth — while the
        // engine fired the back face's ability (issue #240). The
        // view already resolves the active face.
        if !perm.oracle_text.is_empty() {
            d.push((None, String::new()));
            Self::push_oracle(&mut d, Color::Yellow, &perm.oracle_text);
        }

        // A double-faced card's other face (CR 712.2): what it transforms
        // into, or back into. The deck page shows a back face; this page,
        // the one for the permanent that will actually transform, did not
        // (#777). Which face is up is read from the name the view shows.
        let registry = mtg_engine::cards::CardRegistry::with_all_cards();
        let other = registry.get(perm.card_id).and_then(|b| b.back_face_data())
            .and_then(|back| if back.name == perm.name { registry.card_data(perm.card_id) } else { Some(back) });
        if let Some(other) = other {
            d.push((None, String::new()));
            d.push((Some(Color::Cyan), format!("  Other face: {}", other.name)));
            Self::push_oracle(&mut d, Color::Yellow, &other.oracle_text);
        }

        // CR 707.9a: what the copy effect's "except it has ..." added. The
        // text above is the COPIED card's and says nothing about it, so an
        // Evil Twin clone's destroy ability was offered in the action menu
        // one keypress away and printed nowhere here — two permanents with
        // the same name, the same P/T and different ability sets read
        // identically (issue #501).
        if !perm.granted_abilities.is_empty() {
            d.push((None, String::new()));
            for ability in &perm.granted_abilities {
                Self::push_oracle(&mut d, Color::Yellow, ability);
            }
            d.push((None, "  (gained as it entered as a copy — CR 707.9a)".to_string()));
        }
        d
    }

    /// Show a detail page painted by `paint` until it is left: n and p turn
    /// its pages, anything else returns. Laid out at the size it is painted
    /// at, so a resize rewraps it and n/p turn the page the repaint drew.
    fn run_detail_page(paint: impl Fn(&mut std::io::Stdout, usize, usize, usize) -> (usize, usize, usize, usize)) {
        let offset = std::cell::Cell::new(0usize);
        let laid = std::cell::Cell::new((0usize, 0usize, 0usize));
        let detail = || {
            let mut out = stdout();
            clear_frame(&mut out);
            let (term_w, term_h) = terminal::size().unwrap_or((80, 24));
            let (start, end, n, avail) = paint(&mut out, term_w as usize, term_h as usize, offset.get());
            offset.set(start);
            laid.set((end, n, avail));
            let _ = out.flush();
        };
        loop {
            detail();
            let input = Self::read_line_redrawing("", &detail);
            let (end, n, avail) = laid.get();
            match input.trim() {
                "n" if end < n => offset.set(end),
                "p" => offset.set(offset.get().saturating_sub(avail)),
                "n" => {}
                _ => break,
            }
        }
    }

    /// An oracle text's paragraphs as detail lines, in `color`.
    fn push_oracle(d: &mut Vec<(Option<Color>, String)>, color: Color, text: &str) {
        d.extend(text.split('\n').map(|p| (Some(color), format!("  {p}"))));
    }

    /// Paint the page of a permanent's detail lines that starts at line
    /// `offset`, on a pane `w` x `h`: the name, the lines wrapped to the
    /// width, and the footer. Returns the page's first line, the line after
    /// its last, how many lines there are and how many a page holds, for
    /// n/p after the read. Wraps its own writer for the same reason
    /// `paint_paged_page` does (#470).
    ///
    /// Every line is wrapped here, under its own indent: five label lines
    /// were printed whole and the terminal split them mid-word, and the
    /// page had no pager, so at 10 rows the name, type and colour had
    /// scrolled off with no way back (#962).
    fn paint_permanent_detail(out: &mut impl Write, view: &GameView, perm: &PermanentView,
                              w: usize, h: usize, offset: usize) -> (usize, usize, usize, usize) {
        Self::paint_detail_page(out, &perm.name, Self::permanent_detail_lines(view, perm), w, h, offset)
    }

    /// Paint one page of a detail page: ` {name}` as its heading, `lines`
    /// wrapped to `w` under their own indents, and the footer, wrapped too.
    /// Returns the page's first line, the line after its last, how many
    /// lines there are and how many a page holds, for `run_detail_page`.
    /// Wraps its own writer for the same reason `paint_paged_page` does
    /// (#470). The inspector's page and the deck browser's both come here
    /// (#962).
    fn paint_detail_page(out: &mut impl Write, name: &str, lines: Vec<(Option<Color>, String)>,
                         w: usize, h: usize, offset: usize) -> (usize, usize, usize, usize) {
        let out = &mut CrlfWriter::new(out);
        let lines: Vec<(Option<Color>, String)> = lines
            .into_iter()
            .flat_map(|(c, t)| {
                if t.is_empty() {
                    vec![(c, t)]
                } else {
                    Self::wrap_indented(&t, w.saturating_sub(1)).into_iter().map(|l| (c, l)).collect()
                }
            })
            .collect();
        let n = lines.len();
        let title = format!(" {name}");
        // The heading at its widest, and the footer under a blank row.
        let widest = format!("{title} (lines {n}-{n} of {n})");
        // The heading and footer are wrapped like the lines, measured at
        // the tallest they may be.
        let footer_lines = |f: &str| Self::wrap_indented(f, w.saturating_sub(1));
        let chrome = footer_lines(&widest).len()
            + 1
            + Self::input_footer_rows(VIEWER_PAGED_FOOTER, w).len()
                .max(Self::input_footer_rows(DETAIL_FOOTER, w).len());
        let avail = Self::viewer_avail(h, chrome);
        let (start, shown, paged) = Self::menu_page_lines(&vec![1; n], avail, offset, 0);
        let end = start + shown;
        let heading = if paged {
            format!("{title} (lines {}-{end} of {n})", start + 1)
        } else {
            title
        };
        for line in footer_lines(&heading) {
            Self::print_colored(out, Color::Cyan, &line);
        }
        for (color, line) in &lines[start..end] {
            match color {
                Some(c) => {
                    let _ = execute!(out, SetForegroundColor(*c), Print(format!("{line}\n")), ResetColor);
                }
                None => {
                    let _ = execute!(out, Print(format!("{line}\n")));
                }
            }
        }
        let footer = Self::pager_footer(if paged { VIEWER_PAGED_FOOTER } else { DETAIL_FOOTER }, w);
        let _ = execute!(out, Print(format!("\n{footer}")));
        (start, end, n, avail)
    }

    fn show_battlefield_inspector(view: &GameView) {
        // No registry lookup: everything this page shows about a permanent
        // comes from the view, which resolves the face that is up. Reading
        // the registry by `card_id` is what gave a transformed permanent its
        // front face's text and P/T (issue #240).
        let all_perms = Self::inspect_permanents(view);
        let rows = Self::inspect_rows(view);
        let page = std::cell::Cell::new(0usize);
        let notice: std::cell::RefCell<Option<String>> = std::cell::RefCell::new(None);
        // What the last paint laid out — heights, room, where the page
        // ended, whether it paged — for n/p after the read. A resize
        // repaints the page at the new size (#778).
        let laid = std::cell::RefCell::new((Vec::<usize>::new(), 0usize, 0usize, false));
        let paint = || {
            let mut out = stdout();
            clear_frame(&mut out);
            let (term_w, term_h) = terminal::size().unwrap_or((80, 24));
            let (w, h) = (term_w as usize, term_h as usize);
            let heights: Vec<usize> = rows.iter()
                .map(|(_, t)| Self::pager_rows(t, w).len())
                .collect();
            let widest_heading = format!(
                " INSPECT BATTLEFIELD (showing {n}-{n} of {n} rows)", n = rows.len());
            let chrome = Self::pager_lines(&widest_heading, w)
                + 2
                + Self::input_footer_rows(DECK_PAGED_FOOTER, w).len();
            let avail = Self::viewer_avail(h, chrome);
            let (start, shown, paged) = Self::menu_page_lines(&heights, avail, page.get(), 0);
            page.set(start);
            let end = start + shown;

            let heading = if paged {
                format!(" INSPECT BATTLEFIELD (showing {}-{} of {} rows)",
                    start + 1, end, rows.len())
            } else {
                " INSPECT BATTLEFIELD".to_string()
            };
            let footer = Self::viewer_footer(unheld(notice.borrow().as_deref()).map(str::to_string),
                if paged { DECK_PAGED_FOOTER }
                else { "  Enter number for details, or press enter to return: " }, w);
            Self::paint_inspect_page(&mut out, &heading, &rows[start..end], &footer, w);
            let _ = out.flush();
            *laid.borrow_mut() = (heights, avail, end, paged);
        };

        loop {
            paint();
            let input = Self::read_line_redrawing("", &paint);
            notice.borrow_mut().take();
            let (heights, avail, end, paged) = laid.borrow().clone();

            if input.is_empty() { return; }
            let typed = input.trim();
            match typed {
                "n" if end < rows.len() => { page.set(end); continue; }
                "p" if page.get() > 0 => {
                    page.set(Self::prev_menu_offset_lines(&heights, avail, page.get(), 0));
                    continue;
                }
                _ => {}
            }

            if let Ok(i) = typed.parse::<usize>() {
                if i < all_perms.len() {
                    let perm = all_perms[i];
                    Self::run_detail_page(|out, w, h, offset|
                        Self::paint_permanent_detail(out, view, perm, w, h, offset));
                    continue;
                }
            }
            // Anything else: say so. A viewer that repaints the identical
            // page is indistinguishable from a hung one (#563).
            *notice.borrow_mut() = Some(Self::viewer_refusal(
                typed, all_perms.len(), paged, page.get() == 0, end >= rows.len()));
        }
    }

    /// A viewer's footer: the blank row that leads it — or, in that row, a
    /// refusal notice clipped to it — then the key hint.
    ///
    /// The notice used to be a row of its own added to the chrome, which
    /// shrank the page and re-paged it from the same start: "Already at the
    /// last page." evicted that page's last row, and the next `n` reached a
    /// page the notice had just said did not exist (#699). Sharing the blank
    /// row keeps every page the same size whether a notice shows or not.
    fn viewer_footer(notice: Option<String>, hint: &str, w: usize) -> String {
        match notice {
            Some(n) => {
                let room = w.saturating_sub(3);
                // Cut keeping what it says to do, as the prompts' refusals
                // are (#1020's review).
                let n = Self::notice_rows(&n, room, 1).concat();
                format!("  {n}\n{hint}")
            }
            None => format!("\n{hint}"),
        }
    }

    /// What a full-screen viewer says about input it will not act on.
    ///
    /// The deck browser and the battlefield inspector were the only two
    /// readers in this file that answered nothing: an out-of-range number
    /// or junk text fell off the end of a bare `if let Ok(idx) =
    /// input.parse()` with no `else`, and the page was repainted
    /// unchanged. That is the hang-lookalike every other screen here has
    /// an issue behind — #76 for the menu, #122 for the target chooser,
    /// #42 for the yes/no, #124 for an empty filter — and both viewers
    /// advertise themselves as prompts in their own footer, "Enter number
    /// for details" (#563).
    ///
    /// The typed token is quoted, not the parsed one: `007` and `7` are
    /// different things to have typed, and #322 makes `0<Tab>7` a third
    /// (#562).
    fn viewer_refusal(
        input: &str,
        entries: usize,
        paged: bool,
        at_first: bool,
        at_last: bool,
    ) -> String {
        match input {
            "n" if paged && at_last => "Already at the last page.".to_string(),
            "p" if paged && at_first => "Already at the first page.".to_string(),
            _ if entries == 0 => {
                format!("Invalid input '{}' — nothing here to show; press enter to return",
                    quote_input(input))
            }
            _ => {
                let paging = if paged { "n/p to page, " } else { "" };
                format!("Invalid input '{}' — enter a number 0-{}, {paging}or press enter to \
return",
                    quote_input(input), entries - 1)
            }
        }
    }

    /// How many rows a full-screen viewer has for its entries: the pane less
    /// the chrome around them.
    ///
    /// The chrome is the caller's to measure, because it wraps too. Assuming
    /// one row for the heading and one for the footer is what let a 47-column
    /// heading on a 34-column pane push the entries a row over the window, so
    /// the terminal scrolled the heading — the only thing that says which
    /// slice is showing — off the top (#365).
    fn viewer_avail(term_h: usize, chrome_rows: usize) -> usize {
        term_h.saturating_sub(chrome_rows).max(1)
    }

    /// A pager's heading, wrapped by `pager_rows` (#963's review), and the
    /// blank row under it.
    fn paint_pager_heading(out: &mut impl Write, heading: &str, w: usize) {
        for row in Self::pager_rows(heading, w) {
            // Ends its own row.
            Self::print_colored(out, Color::Cyan, &row);
        }
        let _ = execute!(out, Print("\n"));
    }

    /// A full-screen page's footer rows, each line wrapped by `pager_rows`
    /// (#963's review). The last is left open for the input, and ends far
    /// enough short of the echo's bound — the middle panel's border — to
    /// leave it `LINE_ECHO_ROOM`: the deck browser's 68-column paged
    /// footer left a 69-column terminal no room to show what was typed
    /// (#964's review).
    fn input_footer_rows(footer: &str, w: usize) -> Vec<String> {
        let lines: Vec<&str> = footer.split('\n').collect();
        let last_w = (Self::middle_panel_edge_at(w).saturating_sub(LINE_ECHO_ROOM) + 1).clamp(2, w.max(2));
        lines.iter().enumerate()
            .flat_map(|(i, l)| Self::pager_rows(l, if i + 1 == lines.len() { last_w } else { w }))
            .collect()
    }

    /// `input_footer_rows`, as printed.
    fn pager_footer(footer: &str, w: usize) -> String {
        Self::input_footer_rows(footer, w).join("\n")
    }

    /// The rows `pager_footer` paints for one of its lines.
    fn pager_lines(text: &str, w: usize) -> usize {
        Self::pager_rows(text, w).len()
    }

    /// A pager's row as the page draws it `w` columns wide: wrapped at a
    /// word by `wrap_row`, each continuation under the row's own indent, and
    /// one column short of the edge, as `oracle_lines` is. The `d`, `l`, `g`,
    /// `e` and `s` pages left long rows to the terminal, which broke them
    /// mid-token at 30-40 columns ("{1}{R" / "}", "2" / "/1") and started
    /// every continuation at column 0 (#963). The page's heights are these
    /// rows' count, so a page still fits the pane it is measured for (#365).
    fn pager_rows(text: &str, w: usize) -> Vec<String> {
        let width = w.saturating_sub(1).max(1);
        let body = text.trim_start_matches(' ');
        // An indent wider than half the row would leave the text a sliver.
        let indent = (text.len() - body.len()).min(width / 2);
        let pad = " ".repeat(indent);
        Self::wrap_row(body, width - indent).into_iter()
            .map(|r| format!("{pad}{r}"))
            .collect()
    }

    /// An `InfoLine`'s text as printed: a mana line sits behind three spaces.
    fn info_line_text(line: &InfoLine) -> String {
        match line {
            InfoLine::Plain(s) | InfoLine::Bold(s) | InfoLine::Dim(s) => s.clone(),
            InfoLine::Mana(s) => format!("   {s}"),
        }
    }

    /// Full-screen paged line viewer shared by the `l`/`g`/`e` info views.
    /// The old printers dumped every line unclamped, so anything taller
    /// than the terminal scrolled off the top with no way back and no
    /// notice (issues #101/#102). This clamps to the terminal height,
    /// pages with n/p, and always says which slice is showing.
    /// `start_at_end` opens on the last WINDOW — a full screen ending at the
    /// last entry. It used to open on the last page *index*, whose page holds
    /// `len % page_size` entries, so a 44-entry log on a 45-row terminal
    /// opened showing three lines and 39 blank rows, and the taller the
    /// terminal the worse the remainder (#354). The list views open at the
    /// top.
    /// Paint one page of a `show_paged_lines` viewer: heading, a blank row,
    /// the entries, then the footer.
    ///
    /// Split out of the loop so the bytes a page puts on the terminal can be
    /// painted into a buffer and checked. It wraps the writer itself rather
    /// than taking a wrapped one, so the CRLF guarantee (#470) belongs to the
    /// painting and not to a caller that has to remember it.
    fn paint_paged_page(out: &mut impl Write, heading: &str, lines: &[InfoLine], footer: &str, w: usize) {
        let out = &mut CrlfWriter::new(out);
        Self::paint_pager_heading(out, heading, w);
        for line in lines {
            for row in Self::pager_rows(&Self::info_line_text(line), w) {
                match line {
                    InfoLine::Plain(_) => {
                        let _ = execute!(out, Print(format!("{row}\n")));
                    }
                    InfoLine::Bold(_) => {
                        let _ = execute!(out, SetAttribute(Attribute::Bold),
                            Print(format!("{row}\n")), SetAttribute(Attribute::Reset));
                    }
                    InfoLine::Dim(_) => {
                        let _ = execute!(out, SetAttribute(Attribute::Dim),
                            Print(format!("{row}\n")), SetAttribute(Attribute::Reset));
                    }
                    InfoLine::Mana(_) => {
                        Self::print_with_mana(out, &row, None);
                        let _ = execute!(out, Print("\n"));
                    }
                }
            }
        }
        let _ = execute!(out, Print(Self::pager_footer(footer, w)));
    }

    fn show_paged_lines(title: &str, lines: &[InfoLine], start_at_end: bool) {
        // Laid out at the terminal's size when it is painted, not once: a
        // resize repaints the page for the new size, and n/p turn the page
        // the repaint drew (#778). Measured once, outside the loop, a page
        // stayed laid out for the old size even after a keystroke.
        let layout = || -> (Vec<usize>, usize) {
            let (term_w, term_h) = terminal::size().unwrap_or((80, 24));
            let (w, h) = (term_w as usize, term_h as usize);
            // Pages are measured in the rows the entries actually take once
            // the terminal wraps them, not in entries (#365).
            let heights: Vec<usize> = lines.iter()
                .map(|l| Self::pager_rows(&Self::info_line_text(l), w).len())
                .collect();
            // The heading is measured at its widest — which slice it names is
            // not known until the page is chosen, the same bind
            // `marker_lines` solves for the menu's marker.
            let n = lines.len();
            let widest_heading = format!("{title} (showing {n}-{n} of {n})");
            let chrome = Self::pager_lines(&widest_heading, w)
                + 1
                + Self::input_footer_rows(VIEWER_PAGED_FOOTER, w).len();
            (heights, Self::viewer_avail(h, chrome))
        };
        // The last window is the page that ends at the last entry, which is
        // exactly what `p` from the top already means.
        let offset = std::cell::Cell::new(if start_at_end {
            let (heights, avail) = layout();
            Self::prev_menu_offset_lines(&heights, avail, 0, 0)
        } else {
            0
        });
        let laid = std::cell::RefCell::new((Vec::<usize>::new(), 0usize, 0usize));
        let paint = || {
            let (heights, avail) = layout();
            let (start, shown, paged) = Self::menu_page_lines(&heights, avail, offset.get(), 0);
            offset.set(start);
            let end = start + shown;
            let mut out = stdout();
            clear_frame(&mut out);
            let heading = if paged {
                format!("{} (showing {}-{} of {})", title, start + 1, end, lines.len())
            } else {
                title.to_string()
            };
            let footer = if paged {
                VIEWER_PAGED_FOOTER
            } else {
                "  Press enter to return..."
            };
            let w = terminal::size().map_or(80, |(w, _)| w as usize);
            Self::paint_paged_page(&mut out, &heading, &lines[start..end], footer, w);
            let _ = out.flush();
            *laid.borrow_mut() = (heights, avail, end);
        };
        loop {
            paint();
            let input = Self::read_line_redrawing("", &paint);
            let (heights, avail, end) = laid.borrow().clone();
            match input.trim() {
                "n" if end < lines.len() => offset.set(end),
                "n" => {}
                // `p` from the top stays at the top: a viewer scrolls, it
                // does not wrap around the way the action menu does.
                "p" if offset.get() > 0 =>
                    offset.set(Self::prev_menu_offset_lines(&heights, avail, offset.get(), 0)),
                "p" => {}
                _ => return,
            }
        }
    }

    /// Full-screen graveyards view, shared by the menu's `g` shortcut and
    /// the combat prompts (issue #120).
    /// A card as the zone viewers list it: name, cost, and P/T if it has one.
    fn zone_card_text(card: &mtg_engine::view::CardView) -> String {
        let cost = card.cost.as_ref().map(|c| format!(" {c}")).unwrap_or_default();
        let pt = match (card.power, card.toughness) {
            (Some(p), Some(t)) => format!(" {p}/{t}"),
            _ => String::new(),
        };
        format!("{}{}{}", card.name, cost, pt)
    }

    /// Lay out a two-sided zone view: your side first, then the opponent's,
    /// each headed with its name and count.
    ///
    /// Every pane in this program is anchored to the player looking at it —
    /// the battlefield pane puts `▸ You:` at the bottom and `Opp:` at the
    /// top, the inspector heads with "Your permanents:", `e` lists your
    /// exile first. `g` was the exception: it walked `view.graveyards`,
    /// which is built by iterating `state.players` and so is p0-first by
    /// construction, and labelled each block after the fact. The same key
    /// in the same game therefore put "your" graveyard at the top for p0
    /// and at the bottom for p1 — and in a hotseat game the screen
    /// alternates between the two seats every few keystrokes, so the two
    /// layouts alternated with them, while the block a player read first
    /// was whichever one happened to be on top (issue #367).
    ///
    /// One layout for both viewers, so the convention has one definition
    /// and the next zone view cannot pick the other one.
    fn two_sided_zone<C>(
        zone: &str,
        yours: &[C],
        theirs: &[C],
        row: impl Fn(&C) -> InfoLine,
    ) -> Vec<InfoLine> {
        let mut lines: Vec<InfoLine> = Vec::new();
        for (who, cards) in [("Your", yours), ("Opponent's", theirs)] {
            lines.push(InfoLine::Bold(format!(" {} {} ({}):", who, zone, cards.len())));
            if cards.is_empty() {
                lines.push(InfoLine::Plain("   (empty)".into()));
            } else {
                lines.extend(cards.iter().map(&row));
            }
            lines.push(InfoLine::Plain(String::new()));
        }
        lines
    }

    /// What `g` shows, apart from the painting — separated so the layout is
    /// checkable without a terminal, the way `inspect_rows` is.
    fn graveyard_lines(view: &GameView) -> Vec<InfoLine> {
        let pile = |mine: bool| -> Vec<&mtg_engine::view::CardView> {
            view.graveyards.iter()
                .filter(|(pid, _)| (*pid == view.you) == mine)
                .flat_map(|(_, cards)| cards.iter())
                .collect()
        };
        Self::two_sided_zone("graveyard", &pile(true), &pile(false),
            |card| InfoLine::Mana(Self::zone_card_text(card)))
    }

    fn show_graveyards(view: &GameView) {
        Self::show_paged_lines(" GRAVEYARDS", &Self::graveyard_lines(view), false);
    }

    /// Full-screen exile view, shared like `show_graveyards` (issue #120).
    /// The headline of one stack entry: what it is, whose it is, and its
    /// announced X.
    ///
    /// X is announced as the spell is cast (CR 601.2b) and the stack is a
    /// public zone (CR 400.2), so both seats are entitled to it — a Devil's
    /// Play for 12 and one for 0 used to be character-for-character
    /// identical on screen, which made responding to an X spell guesswork
    /// (issue #259).
    fn stack_entry_headline(view: &GameView, item: &mtg_engine::view::StackItemView) -> String {
        let who = if item.controller == view.you { "you" } else { "opp" };
        // Which permanent or card this entry is for. CR 400.2 makes the
        // stack public IN FULL, and this was the one public zone printing no
        // ids: five simultaneous triggers from five same-named permanents
        // were five byte-identical rows, on a board where exactly one of
        // them would do anything. The ordering prompt one keystroke earlier
        // told all five apart (#116) and so did the log afterwards (#326);
        // only the screen recording the decision could not (#555).
        let id = item.source_id.map(|s| format!(" (#{})", s.0)).unwrap_or_default();
        // The spell or ability resolving now, asking its question or having
        // ended the game: it is on the stack, and the pane read "(empty)"
        // (#766, #833).
        let resolving = if item.resolving { " — resolving" } else { "" };
        match item.x_value {
            Some(x) => format!("{}{id} (X={x}) ({who}){resolving}", item.name),
            None => format!("{}{id} ({who}){resolving}", item.name),
        }
    }

    /// The STACK pane's rows, top first, each with whether it is printed dim
    /// (a target line), and the marker for the row held back under them.
    ///
    /// The rows are 1..body_h-1 of the pane; row body_h is the marker's, so a
    /// stack the panel cannot hold says so rather than looking short (#247).
    ///
    /// An entry is laid out whole or not at all, and the marker counts what is
    /// not on screen. It used to print an entry's rows until they ran out and
    /// then count that entry in "N more" as well, so one object whose target
    /// line was cut read as a second object (#959). The one exception is the
    /// top entry, which is printed as far as it fits when it alone is taller
    /// than the pane — the object about to resolve is never left off — and the
    /// marker then says it is cut rather than counting it.
    pub(crate) fn stack_pane_rows(
        view: &GameView,
        max_w: usize,
        body_h: usize,
    ) -> (Vec<(String, bool)>, Option<String>) {
        let room = body_h.saturating_sub(1);
        let mut rows: Vec<(String, bool)> = Vec::new();
        let mut shown = 0usize;
        let mut cut = false;
        for item in &view.stack {
            let mut entry: Vec<(String, bool)> = Self::word_wrap(&Self::stack_entry_headline(view, item), max_w)
                .into_iter().map(|l| (l, false)).collect();
            entry.extend(item.targets.iter()
                .flat_map(|t| Self::stack_target_pane_lines(view, t, max_w))
                .map(|l| (l, true)));
            if rows.len() + entry.len() <= room {
                rows.extend(entry);
                shown += 1;
                continue;
            }
            if shown == 0 {
                entry.truncate(room);
                rows.extend(entry);
                cut = true;
            }
            break;
        }
        let hidden = view.stack.len() - shown - usize::from(cut);
        let text = match (cut, hidden) {
            (false, 0) => return (rows, None),
            (false, n) => format!(" … {n} more — s to see them all"),
            (true, 0) => " … cut — s to see it whole".to_string(),
            (true, n) => format!(" … cut, {n} more — s to see them all"),
        };
        (rows, Some(clip_cols(&text, max_w)))
    }

    /// One target's line in the STACK pane, wrapped to `width` under a
    /// hanging indent.
    ///
    /// It was clipped, and the pane is a fifth of the terminal: at 40
    /// columns "-> Shimmering Grotto (opp) (#82)" lost its last two
    /// characters and printed "(#8", which is a real and different object
    /// (issue #620). An id cut short is worse than no id, so nothing is cut
    /// — the entry takes another line, the way its headline already did.
    fn stack_target_pane_lines(view: &GameView, target: &Target, width: usize) -> Vec<String> {
        const LEAD: &str = " -> ";
        const HANG: &str = "    ";
        let full = Self::stack_target_line(view, target);
        let body = full.strip_prefix(LEAD).unwrap_or(&full);
        Self::word_wrap(body, width.saturating_sub(LEAD.len()).max(1))
            .into_iter().enumerate()
            .map(|(i, l)| format!("{}{l}", if i == 0 { LEAD } else { HANG }))
            .collect()
    }

    /// " -> Grizzly Bears 2/2 (opp)" for one chosen target.
    fn stack_target_line(view: &GameView, target: &Target) -> String {
        match target {
            // perm_name carries the (your)/(opp) marker and resolves
            // non-battlefield objects too (#100).
            // With the id, because the chooser that picked this target
            // distinguished its rows by id and the stack recording the
            // choice could not — four "Merciless Predator 3/2 (your)" on the
            // board and one on the stack, with no way to say which (#555).
            // `perm_name` itself stays as it is: the choosers append the id
            // themselves, and every action row would carry two.
            Target::Object(id) => format!(" -> {} (#{})", Self::perm_name(view, *id), id.0),
            Target::Player(pid) =>
                if *pid == view.you { " -> you".into() } else { " -> opp".into() },
            Target::Illegal =>
                unreachable!("Target::Illegal is substituted at resolution; it is never offered to a player"),
        }
    }

    /// The whole stack, paged, top first.
    ///
    /// The STACK panel is a third of the pane tall and used to render into it
    /// until it ran out of rows and then stop — no count, no marker, and the
    /// last entry cut off mid-entry, so a 94-object stack looked like a
    /// two-and-a-half object one. CR 400.2 makes the stack public in full,
    /// and there was no other view in the CLI that showed it (issue #247).
    fn show_stack(view: &GameView) {
        let mut lines: Vec<InfoLine> = Vec::new();
        if view.stack.is_empty() {
            lines.push(InfoLine::Plain("  (empty)".into()));
        } else {
            lines.push(InfoLine::Bold(format!(
                " {} object(s) on the stack, top first:", view.stack.len())));
            for (i, item) in view.stack.iter().enumerate() {
                lines.push(InfoLine::Plain(format!(
                    "  {i}: {}", Self::stack_entry_headline(view, item))));
                for target in &item.targets {
                    lines.push(InfoLine::Dim(format!("     {}",
                        Self::stack_target_line(view, target).trim_start())));
                }
            }
        }
        Self::show_paged_lines(" STACK", &lines, false);
    }

    /// What `e` shows, apart from the painting.
    fn exile_lines(view: &GameView) -> Vec<InfoLine> {
        let your_exile: Vec<_> = view.exile.iter().filter(|c| c.owner == view.you).collect();
        let opp_exile: Vec<_> = view.exile.iter().filter(|c| c.owner != view.you).collect();
        Self::two_sided_zone("exile", &your_exile, &opp_exile,
            |card| InfoLine::Plain(format!("   {}", Self::zone_card_text(card))))
    }

    fn show_exile(view: &GameView) {
        Self::show_paged_lines(" EXILE", &Self::exile_lines(view), false);
    }

    fn show_log(log: &[String]) {
        let lines: Vec<InfoLine> = if log.is_empty() {
            vec![InfoLine::Plain("  (no events yet)".into())]
        } else {
            log.iter().map(|e| InfoLine::Dim(format!("  {e}"))).collect()
        };
        // Open on the final page: the most recent events are what a player
        // pressing `l` mid-game is usually after.
        Self::show_paged_lines(" GAME LOG", &lines, true);
    }

    /// Paint one page of the deck browser: heading, a blank row, the deck
    /// rows, then the footer. Wraps its own writer for the same reason
    /// `paint_paged_page` does (#470).
    fn paint_deck_page(out: &mut impl Write, heading: &str, rows: &[(String, String)], footer: &str, w: usize) {
        let out = &mut CrlfWriter::new(out);
        Self::paint_pager_heading(out, heading, w);

        for (idx, tail) in rows {
            // Wrapped here, at a word, not by the terminal (#963). The
            // index is bold on the first row.
            for (n, row) in Self::pager_rows(&format!("{idx}{tail}"), w).into_iter().enumerate() {
                let (head, rest) = if n == 0 && row.starts_with(idx.as_str()) {
                    row.split_at(idx.len())
                } else { ("", row.as_str()) };
                let _ = execute!(out,
                    SetAttribute(Attribute::Bold), Print(head),
                    SetAttribute(Attribute::Reset),
                    Print(format!("{rest}\n")));
            }
        }

        let _ = execute!(out, Print(Self::pager_footer(footer, w)));
    }

    /// Oracle text as the detail pages print it: each paragraph indented by
    /// two and wrapped to `width` under that indent. Printed raw, a line
    /// wider than the terminal was broken by the terminal mid-word ("th" /
    /// "en put a +1/+1 counter"), and every ability after the first began
    /// at column 0 (#777).
    fn oracle_lines(text: &str, width: usize) -> Vec<String> {
        text.split('\n')
            .flat_map(|p| Self::wrap_indented(&format!("  {p}"), width.saturating_sub(1)))
            .collect()
    }

    /// The deck browser's detail page for one card, a line per fact and
    /// unwrapped, as `permanent_detail_lines` gives the inspector's. Its
    /// labels were printed whole and the page had no pager, the twin of
    /// #962's inspector page.
    fn card_detail_lines(data: &mtg_engine::cards::CardData,
                         back: Option<&mtg_engine::cards::CardData>) -> Vec<(Option<Color>, String)> {
        let mut d: Vec<(Option<Color>, String)> = Vec::new();
        let cost = data.cost.as_ref().map_or_else(|| "(none)".into(), |c| format!("{c}"));
        d.push((None, format!("  Mana cost: {cost}")));
        // The whole type line as the card prints it (CR 205.1):
        // supertypes first (issue #333), then types, then the
        // subtypes — which used to be a separate row.
        d.push((None, format!("  Type: {}", mtg_engine::types::type_line(
            &data.supertypes, &data.card_types, &data.subtypes))));
        if let (Some(p), Some(t)) = (data.power, data.toughness) {
            d.push((None, format!("  Power/Toughness: {p}/{t}")));
        }
        if !data.keywords.is_empty() {
            let kws: Vec<String> =
                data.keywords.iter().copied().map(keyword_title).collect();
            d.push((Some(Color::Blue), format!("  Keywords: {}", kws.join(", "))));
        }
        if !data.oracle_text.is_empty() {
            d.push((None, String::new()));
            Self::push_oracle(&mut d, Color::Yellow, &data.oracle_text);
        }
        if let Some(fb) = &data.flashback_cost {
            d.push((Some(Color::Cyan), format!("  Flashback: {fb}")));
        }
        // A double-faced card's other face, as the CARDS pane shows it: the
        // deck page never mentioned Garruk, the Veil-Cursed (#777).
        if let Some(back) = back {
            d.push((None, String::new()));
            d.push((Some(Color::Cyan), format!("  Back face: {}", back.name)));
            d.push((None, format!("  Type: {}", mtg_engine::types::type_line(
                &back.supertypes, &back.card_types, &back.subtypes))));
            if let (Some(p), Some(t)) = (back.power, back.toughness) {
                d.push((None, format!("  Power/Toughness: {p}/{t}")));
            }
            if !back.oracle_text.is_empty() {
                Self::push_oracle(&mut d, Color::Yellow, &back.oracle_text);
            }
        }
        d
    }

    /// Paint one page of the deck browser's detail page for one card.
    fn paint_card_detail(out: &mut impl Write, data: &mtg_engine::cards::CardData,
                         back: Option<&mtg_engine::cards::CardData>,
                         w: usize, h: usize, offset: usize) -> (usize, usize, usize, usize) {
        Self::paint_detail_page(out, &data.name, Self::card_detail_lines(data, back), w, h, offset)
    }

    fn show_deck_browser(view: &GameView) {
        let registry = mtg_engine::cards::CardRegistry::with_all_cards();

        // Count per-zone for each card name the player owns.
        let mut hand_counts: HashMap<String, usize> = HashMap::new();
        let mut board_counts: HashMap<String, usize> = HashMap::new();
        let mut gy_counts: HashMap<String, usize> = HashMap::new();
        let mut exile_counts: HashMap<String, usize> = HashMap::new();

        for card in &view.your_hand {
            *hand_counts.entry(card.name.clone()).or_default() += 1;
        }
        for perm in &view.battlefield {
            if perm.controller != view.you {
                continue;
            }
            // CR 111.1: a token is not a card and does not belong in a deck
            // count. And a permanent showing its back face is still the card
            // it was printed as — counting it under the back face's name put
            // it in the header's total and then dropped it from the list,
            // because no card in the registry has that name (issue #241).
            if perm.is_token {
                continue;
            }
            let printed = registry.card_data(perm.card_id)
                .map_or_else(|| perm.name.clone(), |d| d.name);
            *board_counts.entry(printed).or_default() += 1;
        }
        for (pid, cards) in &view.graveyards {
            if *pid == view.you {
                for card in cards {
                    *gy_counts.entry(card.name.clone()).or_default() += 1;
                }
            }
        }
        for card in &view.exile {
            if card.owner == view.you {
                *exile_counts.entry(card.name.clone()).or_default() += 1;
            }
        }

        // Collect all card names the player owns in any visible zone.
        let mut all_names: Vec<String> = Vec::new();
        for map in [&hand_counts, &board_counts, &gy_counts, &exile_counts] {
            for name in map.keys() {
                if !all_names.contains(name) {
                    all_names.push(name.clone());
                }
            }
        }

        // Library cards
        let mut lib_counts: HashMap<String, usize> = HashMap::new();
        for card in &view.your_library_cards {
            *lib_counts.entry(card.name.clone()).or_default() += 1;
            if !all_names.contains(&card.name) {
                all_names.push(card.name.clone());
            }
        }

        let total_cards: usize = hand_counts.values().sum::<usize>()
            + board_counts.values().sum::<usize>()
            + gy_counts.values().sum::<usize>()
            + exile_counts.values().sum::<usize>()
            + lib_counts.values().sum::<usize>();

        let mut cards: Vec<mtg_engine::cards::CardData> = Vec::new();
        for name in &all_names {
            if let Some(id) = registry.get_id_by_name(name) {
                if let Some(data) = registry.card_data(id) {
                    cards.push(data);
                }
            }
        }
        cards.sort_by(|a, b| a.name.cmp(&b.name));
        let deck_cards: Vec<&mtg_engine::cards::CardData> = cards.iter().collect();

        let rows: Vec<(String, String)> = deck_cards.iter().enumerate().map(|(i, data)| {
            let cost = data.cost.as_ref().map(|c| format!(" {c}")).unwrap_or_default();
            let pt = match (data.power, data.toughness) {
                (Some(p), Some(t)) => format!(" {p}/{t}"),
                _ => String::new(),
            };
            let hand = hand_counts.get(&data.name).copied().unwrap_or(0);
            let b = board_counts.get(&data.name).copied().unwrap_or(0);
            let g = gy_counts.get(&data.name).copied().unwrap_or(0);
            let e = exile_counts.get(&data.name).copied().unwrap_or(0);
            let lib = lib_counts.get(&data.name).copied().unwrap_or(0);
            let total = hand + b + g + e + lib;

            // Build location breakdown
            let mut locs = Vec::new();
            if hand > 0 { locs.push(format!("{hand}hand")); }
            if b > 0 { locs.push(format!("{b}board")); }
            if g > 0 { locs.push(format!("{g}gy")); }
            if e > 0 { locs.push(format!("{e}exile")); }
            if lib > 0 { locs.push(format!("{lib}lib")); }
            let loc_str = if locs.is_empty() { String::new() } else { format!(" ({})", locs.join(", ")) };

            (format!("  {i:>2}"),
             format!(": {}x {}{}{}{}", total, data.name, cost, pt, loc_str))
        }).collect();

        // Clamp to the terminal height and page — an unclamped list
        // scrolled the header and the first entries off the top with no way
        // to reach them (issue #102). A page is as many rows as fit once the
        // terminal wraps them, not a fixed count of entries: at 34 columns
        // four of fourteen deck lines wrapped, so the heading and the first
        // four entries scrolled away — and with the entry count fitting, the
        // footer offered no `n`/`p` to get them back (#365). Laid out when
        // painted, so a resize repaints the page at the new size and n/p
        // turn the page it drew (#778).
        let page = std::cell::Cell::new(0usize);
        let notice: std::cell::RefCell<Option<String>> = std::cell::RefCell::new(None);
        let laid = std::cell::RefCell::new((Vec::<usize>::new(), 0usize, 0usize, false));
        let paint = || {
            let mut out = stdout();
            clear_frame(&mut out);
            let (term_w, term_h) = terminal::size().unwrap_or((80, 24));
            let (w, h) = (term_w as usize, term_h as usize);
            let heights: Vec<usize> = rows.iter()
                .map(|(a, b)| Self::pager_rows(&format!("{a}{b}"), w).len())
                .collect();
            let n = deck_cards.len();
            let widest_heading = format!(
                " YOUR DECK ({total_cards} cards, showing {n}-{n} of {n} entries)");
            // Heading, the blank under it, the blank the footer leads with,
            // and the footer itself.
            let chrome = Self::pager_lines(&widest_heading, w)
                + 2
                + Self::input_footer_rows(DECK_PAGED_FOOTER, w).len();
            let avail = Self::viewer_avail(h, chrome);
            let (start, shown, paged) = Self::menu_page_lines(&heights, avail, page.get(), 0);
            page.set(start);
            let end = start + shown;
            let heading = if paged {
                format!(" YOUR DECK ({total_cards} cards, showing {}-{} of {} entries)",
                    start + 1, end, deck_cards.len())
            } else {
                format!(" YOUR DECK ({total_cards} cards)")
            };
            let footer = Self::viewer_footer(unheld(notice.borrow().as_deref()).map(str::to_string),
                if paged { DECK_PAGED_FOOTER }
                else { "  Enter number for details, or press enter to return: " }, w);
            Self::paint_deck_page(&mut out, &heading, &rows[start..end], &footer, w);
            let _ = out.flush();
            *laid.borrow_mut() = (heights, avail, end, paged);
        };
        loop {
            paint();
            let input = Self::read_line_redrawing("", &paint);
            notice.borrow_mut().take();
            let (heights, avail, end, paged) = laid.borrow().clone();

            if input.is_empty() { return; }
            let typed = input.trim();
            match typed {
                // `page` is a row offset, not a page index: the next page
                // starts where this one ended, and `p` walks back by whole
                // rows rather than by a fixed count that uneven heights made
                // a guess.
                "n" if end < deck_cards.len() => { page.set(end); continue; }
                "p" if page.get() > 0 => {
                    page.set(Self::prev_menu_offset_lines(&heights, avail, page.get(), 0));
                    continue;
                }
                _ => {}
            }

            if let Ok(idx) = typed.parse::<usize>() {
                if idx < deck_cards.len() {
                    let data = deck_cards[idx];
                    let back = registry.get_id_by_name(&data.name)
                        .and_then(|id| registry.get(id))
                        .and_then(|b| b.back_face_data());
                    Self::run_detail_page(|out, w, h, offset|
                        Self::paint_card_detail(out, data, back.as_ref(), w, h, offset));
                    continue;
                }
            }
            // Anything else: say so. A viewer that repaints the identical
            // page is indistinguishable from a hung one (#563).
            *notice.borrow_mut() = Some(Self::viewer_refusal(
                typed, deck_cards.len(), paged, page.get() == 0, end >= deck_cards.len()));
        }
    }

    // ── Combat ─────────────────────────────────────────────────────

    /// Which half of a declare-attackers entry is out of range, or `None`
    /// when every index names something on the screen.
    ///
    /// `N` and `N>pwM` index two different lists — the eligible attackers
    /// and the planeswalkers the defender controls (CR 508.1b). The two
    /// range checks used to be OR'd into one bucket keyed by the ATTACKER
    /// index, so `0>pw1` against one planeswalker answered "Invalid
    /// attacker(s): 0. Valid range is 0-1." — naming an index that was
    /// legal, against the list that was not indexed (issue #287).
    ///
    /// Messages are unprefixed; the caller indents them like every other
    /// refusal in the prompt.
    ///
    /// Each index arrives with the token it was typed as, so the refusal
    /// can name that rather than what `parse` made of it — `007` and `7`
    /// are different things to have typed (issue #562).
    fn attack_index_error(
        indices: &[(usize, &str)],
        walker_attacks: &[((usize, &str), (usize, &str))],
        eligible_len: usize,
        walkers_len: usize,
    ) -> Option<String> {
        // The creature half first: it is what `eligible[..]` is indexed
        // with, and it stays the named error even when the pw index is bad
        // too. The duplicate-index guard runs before this, so it cannot
        // repeat.
        let bad_attackers: Vec<String> = indices.iter().copied()
            .chain(walker_attacks.iter().map(|&(a, _)| a))
            .filter(|&(a, _)| a >= eligible_len)
            .map(|(a, tok)| refused_number(tok, a))
            .collect();
        if !bad_attackers.is_empty() {
            return Some(format!("Invalid attacker(s): {}. Valid range is 0-{}.",
                bad_attackers.join(", "),
                eligible_len.saturating_sub(1)));
        }
        // One planeswalker can be named by two attackers ("0>pw9 1>pw9"),
        // so this half needs the dedup the other half gets for free.
        let mut bad_walkers: Vec<(usize, &str)> = walker_attacks.iter()
            .map(|&(_, w)| w).filter(|&(w, _)| w >= walkers_len).collect();
        bad_walkers.sort_unstable();
        bad_walkers.dedup();
        if bad_walkers.is_empty() {
            return None;
        }
        let named = bad_walkers.iter().map(|&(w, tok)| format!("pw{}", refused_number(tok, w)))
            .collect::<Vec<_>>().join(", ");
        Some(if walkers_len == 0 {
            format!("No planeswalker {named} to attack — the defender controls none, \
                     so use a bare number to attack the player.")
        } else {
            format!("No planeswalker {named}. Attackable planeswalkers are pw0-pw{}.",
                walkers_len - 1)
        })
    }

    /// One `blocker:attacker` pair, resolved to indices.
    ///
    /// The range check used to ride on the same match arm as the parse, so
    /// a well-formed pair whose blocker index was live in the OTHER list on
    /// the same screen ("2:0" with two blockers and three attackers) was
    /// answered with "Invalid. Use 'blocker:attacker' pairs like '0:0 1:1'"
    /// — a lecture on the syntax it had just used correctly (issue #289).
    /// "This isn't a pair of numbers" and "this number isn't on the screen"
    /// are different answers.
    fn parse_block_pair(pair: &str, n_blockers: usize, n_attackers: usize)
        -> Result<(usize, usize), String>
    {
        const SYNTAX: &str = "Invalid. Use 'blocker:attacker' pairs like '0:0 1:1'.";
        let parts: Vec<&str> = pair.split(':').collect();
        if parts.len() != 2 {
            return Err(SYNTAX.into());
        }
        let (Some(b), Some(a)) = (read_index(parts[0]), read_index(parts[1])) else {
            return Err(SYNTAX.into());
        };
        if b >= n_blockers {
            return Err(if n_blockers == 0 {
                "You have no blockers.".to_string()
            } else {
                format!("No blocker {}. Your blockers are 0-{}.",
                    refused_number(parts[0], b), n_blockers - 1)
            });
        }
        if a >= n_attackers {
            return Err(if n_attackers == 0 {
                "There are no attackers.".to_string()
            } else {
                format!("No attacker {}. Attackers are 0-{}.",
                    refused_number(parts[1], a), n_attackers - 1)
            });
        }
        Ok((b, a))
    }

    fn choose_attackers(view: &GameView, prompt: &CombatPrompt) -> Action {
        begin_decision(view.you, "declare-attackers");
        let CombatPrompt::ChooseAttackers { eligible, must_attack, defending_player: defending,
                                            defending_planeswalkers } = prompt else {
            unreachable!()
        };
        let defending = *defending;

        // Layout is computed once; `draw` repaints the whole prompt screen,
        // so the info panes can be offered here and the view restored after
        // one is closed (issue #120).

        // The list pages like the action menu does. It used to print straight
        // down from the cursor with no pager and no marker, so on a 26-row
        // pane a player declared attacks from a list showing two of eight
        // creatures, with nothing saying the other six existed (issue #260).
        let list_offset = std::cell::Cell::new(0usize);
        let list_shown = std::cell::Cell::new(0usize);
        // The rows' heights and the lines they had, so `p` can step back
        // exactly over rows of uneven height (issue #318).
        let list_heights: std::cell::RefCell<Vec<usize>> = std::cell::RefCell::new(Vec::new());
        let list_avail = std::cell::Cell::new(0usize);
        let list_marker_h = std::cell::Cell::new(1usize);
        let draw = || -> u16 {
            let panel_w = Self::middle_panel_width_at(Self::term_width());
            // Rows still owed below the list: the planeswalker block, the
            // hint line (which wraps, so its height is measured, not
            // assumed), the prompt row and the refusal row under it.
            let marker_h = Self::marker_lines(
                eligible.len().saturating_sub(1), MENU_PAGE_KEYS, panel_w);
            let pw_rows = if defending_planeswalkers.is_empty() {
                0
            } else {
                defending_planeswalkers.len() + 1
            };
            // The board gives up the rows this prompt needs, rather than the
            // list being budgeted out of existence below it: the heading, at
            // least one creature, the marker that says how many more there
            // are, and the furniture above (#352).
            // Every row laid out first, so the page is measured in the lines
            // the rows actually take (issue #318).
            let layouts: Vec<CombatRowLayout> = eligible.iter().enumerate().map(|(i, &id)| {
                let tag = if must_attack.contains(&id) { " [MUST ATTACK]" } else { "" };
                Self::combat_row_layout(view, id, eligible, str_cols(&format!("  {i}: ")), tag, panel_w)
            }).collect();
            let heights: Vec<usize> = layouts.iter().map(CombatRowLayout::height).collect();
            // In lines, at least the tallest row's: a page holds a row whole
            // (#775).
            let floor = Self::list_floor_lines(&heights, Self::term_height());
            let list_res = Self::list_reservation(&heights, floor, marker_h);
            // The hint folds before the frame's status rows are covered
            // (#960): the rule, the heading, the list, the planeswalkers and
            // the two input rows are what it leaves room for.
            let hint_lines = Self::fit_hint(&viewer_hints('p'), panel_w, Self::term_height(),
                Self::title_rows(Some("DECLARE ATTACKERS"), None, panel_w) + 1 + list_res + 2 + pw_rows);
            let reserved = 2 + hint_lines.len() + pw_rows;
            Self::render_reserving(view, Some("DECLARE ATTACKERS"), &view.display_log,
                1 + list_res + reserved);
            let mut out = stdout();
            let mut r = cursor::position().unwrap_or((0, 20)).1;
            let h = terminal::size().map_or(30, |(_, h)| h as usize);
            Self::clear_mid_from(&mut out, r);
            let _ = execute!(out, cursor::MoveTo(Self::middle_panel_col(), r),
                SetForegroundColor(Color::Yellow), SetAttribute(Attribute::Bold),
                Print(clip_cols(" Eligible attackers:", panel_w)), SetAttribute(Attribute::Reset), ResetColor);
            r += 1;
            let avail = h.saturating_sub(r as usize + reserved).max(floor);
            let (offset, shown, paged) =
                Self::menu_page_lines(&heights, avail, list_offset.get(), marker_h);
            list_shown.set(shown);
            list_avail.set(avail);
            list_marker_h.set(marker_h);
            *list_heights.borrow_mut() = heights;
            for (i, &id) in eligible.iter().enumerate().skip(offset).take(shown) {
                let color = if must_attack.contains(&id) { Color::Red } else { Color::Reset };
                Self::draw_combat_row(&mut out, Self::middle_panel_col(), &mut r, i,
                    str_cols(&format!("  {i}: ")), &layouts[i], color);
            }

            if paged {
                let marker = Self::page_marker(offset, shown, eligible.len() - 1, MENU_PAGE_KEYS);
                for line in Self::wrap_indented(&marker, panel_w) {
                    let _ = execute!(out, cursor::MoveTo(Self::middle_panel_col(), r),
                        SetAttribute(Attribute::Dim), Print(&line), SetAttribute(Attribute::Reset));
                    r += 1;
                }
            }
            if !defending_planeswalkers.is_empty() {
                let _ = execute!(out, cursor::MoveTo(Self::middle_panel_col(), r),
                    SetForegroundColor(Color::Yellow),
                    Print(Self::clip_closed_or_cut(" Attackable planeswalkers (use N>pwM):", panel_w)), ResetColor);
                r += 1;
                // One row each, as `pw_rows` reserves them: clipped to the
                // panel, not left to wrap over the LOG pane (#963's review).
                for (i, &id) in defending_planeswalkers.iter().enumerate() {
                    let idx = format!("  pw{i}");
                    let row = Self::clip_closed_or_cut(
                        &format!("{idx}: {}", Self::perm_name(view, id)), panel_w);
                    // A panel narrower than the index cuts inside it,
                    // and "…" is not a byte boundary to split at.
                    let (head, tail) = if row.starts_with(idx.as_str()) {
                        row.split_at(idx.len())
                    } else { ("", row.as_str()) };
                    let _ = execute!(out, cursor::MoveTo(Self::middle_panel_col(), r),
                        SetAttribute(Attribute::Bold), Print(head),
                        SetAttribute(Attribute::Reset), Print(tail));
                    r += 1;
                }
            }
            // The public zones are decision inputs during combat (CR 404.2,
            // 406.3), so the info panes are advertised and accepted here as
            // at every other prompt (issue #120).
            for line in &hint_lines {
                let _ = execute!(out, cursor::MoveTo(Self::middle_panel_col(), r),
                    SetAttribute(Attribute::Dim), Print(line), SetAttribute(Attribute::Reset));
                r += 1;
            }
            let _ = execute!(out, cursor::MoveTo(Self::middle_panel_col(), r));
            let _ = out.flush();
            r
        };
        let mut r = draw();

        // CR 508.1d: a declaration that leaves out a creature required and
        // able to attack is illegal — refuse it here, loudly, the way the
        // blocker prompt refuses illegal pairings, instead of letting the
        // engine silently auto-correct it with only a side-log trace (#66).
        // The engine's forced-attackers pass stays as the backstop for
        // non-interactive players.
        let missing_forced = |chosen: &[ObjectId]| -> Vec<ObjectId> {
            must_attack.iter().copied().filter(|id| !chosen.contains(id)).collect()
        };
        let forced_error = |missing: &[ObjectId]| -> String {
            let names: Vec<String> = missing.iter().map(|&id| Self::perm_name(view, id)).collect();
            format!("  {} must attack this combat (CR 508.1d) — include {} in the declaration.",
                names.join(", "),
                missing.iter().map(|id| eligible.iter().position(|e| e == id)
                    .map_or("?".into(), |i| i.to_string()))
                    .collect::<Vec<_>>().join(", "))
        };

        // Rejection messages render inside the pane at the prompt row, not
        // via bare println! at column 0 — those landed on the LOG panel and
        // merged with its text into garbage (issue #110).
        // A refusal is drawn under the prompt and LEFT there while the player
        // retypes: it used to be printed, slept on for 900 ms and then
        // erased, so the message was on screen exactly while the program was
        // not listening and gone by the time it was — the "silent re-render
        // is indistinguishable from a hung game" symptom #76 was filed to
        // prevent, on a timer (issue #291). Everywhere else in this CLI a
        // notice is a render input that survives until the next keystroke.
        let paint_notice = |msg: Option<&str>, r: u16| {
            // A refusal's end is what it says to do, and a bare clip lost it
            // ("— add" of "add blockers or drop the block", #1020): it
            // takes the row under it too where that row is on the screen.
            let room = if (r as usize) + 2 < Self::term_height() { 2 } else { 1 };
            for k in 1..=room as u16 {
                Self::clear_panel_row(&mut stdout(), Self::middle_panel_col(), r + k);
            }
            if let Some(msg) = msg {
                for (k, line) in Self::notice_rows(msg, Self::middle_panel_width_at(Self::term_width()), room).iter().enumerate() {
                    let _ = execute!(stdout(), cursor::MoveTo(Self::middle_panel_col(), r + 1 + k as u16),
                        SetForegroundColor(Color::Red), Print(line), ResetColor);
                }
            }
            // Back to the prompt row: `read_line` prints its prompt at the
            // cursor, so leaving it here put the prompt on the end of the
            // notice.
            let _ = execute!(stdout(), cursor::MoveTo(Self::middle_panel_col(), r));
            let _ = stdout().flush();
        };
        let mut notice: Option<String> = None;

        loop {
            // Clear the row before re-prompting: a rejected entry's characters
            // otherwise stay on screen and visually merge with the next
            // attempt ("7" typed over stale "abc" reads as "7bc" — issue #35).
            Self::clear_panel_row(&mut stdout(), Self::middle_panel_col(), r);
            // The last refusal, held until this attempt is answered (#291).
            paint_notice(notice.as_deref(), r);
            let input = Self::read_line_redrawing(
                Self::attack_prompt(!must_attack.is_empty()), &|| { draw(); });

            // Info panes (issue #120): show, then repaint this prompt.
            match input.as_str() {
                "l" => { Self::show_log(&view.display_log); r = draw(); continue; }
                "g" => { Self::show_graveyards(view); r = draw(); continue; }
                "e" => { Self::show_exile(view); r = draw(); continue; }
                "d" => { Self::show_deck_browser(view); r = draw(); continue; }
                "i" => { Self::show_battlefield_inspector(view); r = draw(); continue; }
                "s" => { Self::show_stack(view); r = draw(); continue; }
                // The list pages like the action menu (issue #260). Indices
                // stay absolute, so any number works from any page.
                "m" => {
                    list_offset.set(Self::next_menu_offset(
                        list_offset.get(), list_shown.get(), eligible.len()));
                    r = draw();
                    continue;
                }
                "p" => {
                    list_offset.set(Self::prev_menu_offset_lines(
                        &list_heights.borrow(), list_avail.get(), list_offset.get(),
                        list_marker_h.get()));
                    r = draw();
                    continue;
                }

                _ => {}
            }

            // Bare Enter means "do nothing" — here as at every other prompt
            // ([enter=pass] at the menu, enter=none at blockers). It used to
            // mean "all": the one prompt where the universal idle key took
            // the most aggressive irreversible action available, tapping the
            // whole board on a key-repeat or a stray Ctrl-D (issue #73).
            // CR 508.1a backs "none": attacking is a choice, and choosing no
            // attackers is always legal (must-attack is enforced below).
            if input.is_empty() || input == "none" || input == "n" {
                if !must_attack.is_empty() {
                    notice = Some(forced_error(&must_attack.iter().copied().collect::<Vec<_>>()));
                    continue;
                }
                return Action::DeclareAttackers { attackers: vec![], planeswalker_attacks: vec![] };
            }
            if input == "all" || input == "a" {
                return Action::DeclareAttackers {
                    attackers: eligible.iter().map(|&id| (id, defending)).collect(),
                    planeswalker_attacks: vec![],
                };
            }

            let tokens: Vec<&str> = input.split(|c: char| c.is_whitespace() || c == ',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            // "N" attacks the player; "N>pwM" sends attacker N at
            // planeswalker M.
            // Each index keeps the token it was typed as, for the refusal
            // to name (#562).
            let mut indices: Vec<(usize, &str)> = Vec::new();
            let mut walker_attacks: Vec<((usize, &str), (usize, &str))> = Vec::new();
            let mut parsed = 0usize;
            for t in &tokens {
                if let Some((a_tok, w_tok)) = t.split_once(">pw") {
                    if let (Some(a), Some(w)) = (read_index(a_tok), read_index(w_tok)) {
                        walker_attacks.push(((a, a_tok), (w, w_tok)));
                        parsed += 1;
                    }
                } else if let Some(i) = read_index(t) {
                    indices.push((i, t));
                    parsed += 1;
                }
            }
            if parsed == tokens.len() {
                // A creature attacks or it doesn't (CR 508.1a): a repeated
                // index is a typo, not a double attack — refuse it loudly
                // (issue #108). The engine de-duplicates too, as the
                // authority for non-interactive players.
                let mut listed: Vec<usize> = indices.iter().map(|&(i, _)| i)
                    .chain(walker_attacks.iter().map(|&((a, _), _)| a))
                    .collect();
                listed.sort_unstable();
                let before_dedup = listed.len();
                listed.dedup();
                if listed.len() != before_dedup {
                    notice = Some("  Duplicate attacker index: list each creature at most once.".to_string());
                    continue;
                }
                let index_error = Self::attack_index_error(
                    &indices, &walker_attacks, eligible.len(), defending_planeswalkers.len());
                if index_error.is_none() {
                    let chosen: Vec<ObjectId> = indices.iter().map(|&(i, _)| eligible[i])
                        .chain(walker_attacks.iter().map(|&((a, _), _)| eligible[a]))
                        .collect();
                    let missing = missing_forced(&chosen);
                    if !missing.is_empty() {
                        notice = Some(forced_error(&missing));
                        continue;
                    }
                    return Action::DeclareAttackers {
                        attackers: indices.iter().map(|&(i, _)| (eligible[i], defending)).collect(),
                        planeswalker_attacks: walker_attacks.iter()
                            .map(|&((a, _), (w, _))| (eligible[a], defending_planeswalkers[w]))
                            .collect(),
                    };
                }
                if let Some(msg) = index_error {
                    notice = Some(format!("  {msg}"));
                }
            } else if defending_planeswalkers.is_empty() {
                notice = Some("  Invalid input. Enter numbers like '0 2', 'all', 'a', or 'none'.".to_string());
            } else {
                // The prompt advertises N>pwM two rows above; a player who
                // mistypes it should be shown the form, not told to enter
                // plain numbers.
                notice = Some("  Invalid input. Enter numbers like '0 2', '0>pw0', 'all', 'a', or 'none'.".to_string());
            }
        }
    }

    fn choose_blockers(view: &GameView, prompt: &CombatPrompt) -> Action {
        begin_decision(view.you, "declare-blockers");
        let CombatPrompt::ChooseBlockers { eligible_blockers, attackers: attacker_ids, legal_blocks, min_blockers } = prompt else {
            unreachable!()
        };

        if eligible_blockers.is_empty() {
            return Action::DeclareBlockers { assignments: vec![] };
        }

        // Layout once; `draw` repaints the whole prompt screen so the info
        // panes can be offered here too (issue #120).

        // Both lists page like the action menu (issue #260): the prompt used
        // to print straight down from the cursor, so a pane that could not
        // hold them lost the tail with nothing saying so — and the block a
        // player types is only as good as the list they can see.
        let atk_offset = std::cell::Cell::new(0usize);
        let atk_shown = std::cell::Cell::new(0usize);
        let blk_offset = std::cell::Cell::new(0usize);
        let blk_shown = std::cell::Cell::new(0usize);
        let draw = || -> u16 {
            let panel_w = Self::middle_panel_width_at(Self::term_width());
            // Rows below: the blockers header, the hint line (measured, since
            // it wraps), the prompt row and the refusal row under it. The two
            // lists split what is left.
            let atk_marker_h = Self::marker_lines(
                attacker_ids.len().saturating_sub(1), ATTACKERS_PAGE_KEYS, panel_w);
            let blk_marker_h = Self::marker_lines(
                eligible_blockers.len().saturating_sub(1), BLOCKERS_PAGE_KEYS, panel_w);
            // Both index spaces have to be on the screen the block is typed
            // into: the two headings, a row of each list, both markers, the
            // hints and the two input rows. Without this the board took every
            // row and the prompt asked for `blocker:attacker` pairs with
            // neither list visible (#352).
            // Rows are laid out whole and the page measured in their lines
            // (issue #318).
            let atk_layouts: Vec<CombatRowLayout> = attacker_ids.iter().enumerate().map(|(i, &id)| {
                // CR 509.1b: say the minimum-blockers requirement (menace,
                // Terror of Kruin Pass) up front — an unmarked menace attacker
                // took a single block the engine then discarded (issue #72).
                let note = min_blockers.get(&id)
                    .map(|min| format!(" [needs {min}+ blockers]"))
                    .unwrap_or_default();
                Self::combat_row_layout(view, id, attacker_ids, str_cols(&format!("  {i}: ")), &note, panel_w)
            }).collect();
            let atk_heights: Vec<usize> = atk_layouts.iter().map(CombatRowLayout::height).collect();
            let blk_layouts: Vec<CombatRowLayout> = eligible_blockers.iter().enumerate().map(|(i, &id)| {
                // Which attackers this creature may legally block (CR 509.1b —
                // evasion like flying is per-pairing, so say it up front).
                let legal: Vec<String> = legal_blocks.get(&id)
                    .map(|atts| attacker_ids.iter().enumerate()
                        .filter(|(_, a)| atts.contains(a))
                        .map(|(ai, _)| ai.to_string())
                        .collect())
                    .unwrap_or_default();
                let note = if legal.len() == attacker_ids.len() {
                    String::new()
                } else if legal.is_empty() {
                    " (can block: none)".to_string()
                } else {
                    format!(" (can block: {})", legal.join(" "))
                };
                Self::combat_row_layout(view, id, eligible_blockers, str_cols(&format!("  {i}: ")), &note, panel_w)
            }).collect();
            let blk_heights: Vec<usize> = blk_layouts.iter().map(CombatRowLayout::height).collect();
            // Each list's floor in lines, at least its tallest row (#775).
            let atk_floor = Self::list_floor_lines(&atk_heights, Self::term_height()).max(1);
            let blk_floor = Self::list_floor_lines(&blk_heights, Self::term_height()).max(1);
            let atk_res = Self::list_reservation(&atk_heights, atk_floor, atk_marker_h);
            let blk_res = Self::list_reservation(&blk_heights, blk_floor, blk_marker_h);
            // Folded before the frame's status rows are covered (#960).
            let hint_lines = Self::fit_hint(&viewer_hints('b'), panel_w, Self::term_height(),
                Self::title_rows(Some("DECLARE BLOCKERS"), None, panel_w) + 2 + atk_res + blk_res + 2);
            Self::render_reserving(view, Some("DECLARE BLOCKERS"), &view.display_log,
                2 + atk_res + blk_res + hint_lines.len() + 2);
            let mut out = stdout();
            let mut r = cursor::position().unwrap_or((0, 20)).1;
            let h = terminal::size().map_or(30, |(_, h)| h as usize);
            Self::clear_mid_from(&mut out, r);
            // Both headings, the hint, and the prompt and refusal rows: what
            // the reservation above asked for besides the two lists.
            let body = h.saturating_sub(r as usize + 4 + hint_lines.len());
            // Each list keeps the floor the reservation above asked for: an
            // even split gave the attackers half the body whatever their
            // floor, which left the blockers under theirs (#774).
            let atk_avail = (body / 2).max(atk_floor)
                .min(body.saturating_sub(blk_res).max(atk_floor));
            let _ = execute!(out, cursor::MoveTo(Self::middle_panel_col(), r),
                SetForegroundColor(Color::Red), SetAttribute(Attribute::Bold),
                Print(clip_cols(" Attackers:", panel_w)), SetAttribute(Attribute::Reset), ResetColor);
            r += 1;
            let (atk_off, atk_n, atk_paged) =
                Self::menu_page_lines(&atk_heights, atk_avail, atk_offset.get(), atk_marker_h);
            atk_shown.set(atk_n);
            for i in atk_off..atk_off + atk_n {
                Self::draw_combat_row(&mut out, Self::middle_panel_col(), &mut r, i,
                    str_cols(&format!("  {i}: ")), &atk_layouts[i], Color::Reset);
            }

            if atk_paged {
                let marker = Self::page_marker(
                    atk_off, atk_n, attacker_ids.len() - 1, ATTACKERS_PAGE_KEYS);
                for line in Self::wrap_indented(&marker, panel_w) {
                    let _ = execute!(out, cursor::MoveTo(Self::middle_panel_col(), r),
                        SetAttribute(Attribute::Dim), Print(&line), SetAttribute(Attribute::Reset));
                    r += 1;
                }
            }
            let _ = execute!(out, cursor::MoveTo(Self::middle_panel_col(), r),
                SetForegroundColor(Color::Green), SetAttribute(Attribute::Bold),
                Print(clip_cols(" Your blockers:", panel_w)), SetAttribute(Attribute::Reset), ResetColor);
            r += 1;
            // Under the list: the hint at its wrapped height, then the
            // prompt and refusal rows. A flat three ran the list past the
            // input row when the hint wrapped (#775's review).
            let blk_avail = h.saturating_sub(r as usize + hint_lines.len() + 2).max(blk_floor);
            let (blk_off, blk_n, blk_paged) =
                Self::menu_page_lines(&blk_heights, blk_avail, blk_offset.get(), blk_marker_h);
            blk_shown.set(blk_n);
            for i in blk_off..blk_off + blk_n {
                Self::draw_combat_row(&mut out, Self::middle_panel_col(), &mut r, i,
                    str_cols(&format!("  {i}: ")), &blk_layouts[i], Color::Reset);
            }

            if blk_paged {
                let marker = Self::page_marker(
                    blk_off, blk_n, eligible_blockers.len() - 1, BLOCKERS_PAGE_KEYS);
                for line in Self::wrap_indented(&marker, panel_w) {
                    let _ = execute!(out, cursor::MoveTo(Self::middle_panel_col(), r),
                        SetAttribute(Attribute::Dim), Print(&line), SetAttribute(Attribute::Reset));
                    r += 1;
                }
            }
            // Blocking is exactly where the public zones are decision inputs
            // (CR 404.2, 406.3) — advertise the info panes here (#120).
            for line in &hint_lines {
                let _ = execute!(out, cursor::MoveTo(Self::middle_panel_col(), r),
                    SetAttribute(Attribute::Dim), Print(line), SetAttribute(Attribute::Reset));
                r += 1;
            }
            let _ = execute!(out, cursor::MoveTo(Self::middle_panel_col(), r));
            let _ = out.flush();
            r
        };
        let mut r = draw();

        // In-pane rejection rendering, as at the attack prompt (#110).
        // A refusal is drawn under the prompt and LEFT there while the player
        // retypes: it used to be printed, slept on for 900 ms and then
        // erased, so the message was on screen exactly while the program was
        // not listening and gone by the time it was — the "silent re-render
        // is indistinguishable from a hung game" symptom #76 was filed to
        // prevent, on a timer (issue #291). Everywhere else in this CLI a
        // notice is a render input that survives until the next keystroke.
        let paint_notice = |msg: Option<&str>, r: u16| {
            // A refusal's end is what it says to do, and a bare clip lost it
            // ("— add" of "add blockers or drop the block", #1020): it
            // takes the row under it too where that row is on the screen.
            let room = if (r as usize) + 2 < Self::term_height() { 2 } else { 1 };
            for k in 1..=room as u16 {
                Self::clear_panel_row(&mut stdout(), Self::middle_panel_col(), r + k);
            }
            if let Some(msg) = msg {
                for (k, line) in Self::notice_rows(msg, Self::middle_panel_width_at(Self::term_width()), room).iter().enumerate() {
                    let _ = execute!(stdout(), cursor::MoveTo(Self::middle_panel_col(), r + 1 + k as u16),
                        SetForegroundColor(Color::Red), Print(line), ResetColor);
                }
            }
            // Back to the prompt row: `read_line` prints its prompt at the
            // cursor, so leaving it here put the prompt on the end of the
            // notice.
            let _ = execute!(stdout(), cursor::MoveTo(Self::middle_panel_col(), r));
            let _ = stdout().flush();
        };
        let mut notice: Option<String> = None;

        loop {
            // Same stale-row clearing as the attack prompt (issue #35), and
            // the same held-until-answered notice row (issue #291).
            Self::clear_panel_row(&mut stdout(), Self::middle_panel_col(), r);
            paint_notice(notice.as_deref(), r);
            let input = Self::read_line_redrawing(
                "  Block (blocker:attacker / enter=none)> ", &|| { draw(); });

            // Info panes (issue #120): show, then repaint this prompt.
            match input.as_str() {
                "l" => { Self::show_log(&view.display_log); r = draw(); continue; }
                "g" => { Self::show_graveyards(view); r = draw(); continue; }
                "e" => { Self::show_exile(view); r = draw(); continue; }
                "d" => { Self::show_deck_browser(view); r = draw(); continue; }
                "i" => { Self::show_battlefield_inspector(view); r = draw(); continue; }
                "s" => { Self::show_stack(view); r = draw(); continue; }
                // Two lists, two pagers — indices stay absolute, so any
                // number works from any page (issue #260).
                "m" => {
                    atk_offset.set(Self::next_menu_offset(
                        atk_offset.get(), atk_shown.get(), attacker_ids.len()));
                    r = draw();
                    continue;
                }
                "b" => {
                    blk_offset.set(Self::next_menu_offset(
                        blk_offset.get(), blk_shown.get(), eligible_blockers.len()));
                    r = draw();
                    continue;
                }
                _ => {}
            }

            // Same declining vocabulary as the attack prompt: a player who
            // just learned 'none' there will type it here (issue #117).
            if input.is_empty() || input == "none" || input == "n" {
                return Action::DeclareBlockers { assignments: vec![] };
            }

            let mut assignments = Vec::new();
            let mut error: Option<String> = None;
            for pair in input.split(|c: char| c.is_whitespace() || c == ',').filter(|s| !s.is_empty()) {
                let (b, a) = match Self::parse_block_pair(
                    pair, eligible_blockers.len(), attacker_ids.len())
                {
                    Ok(indices) => indices,
                    Err(msg) => { error = Some(msg); break; }
                };
                let (blocker, attacker) = (eligible_blockers[b], attacker_ids[a]);
                // CR 509.1b: refuse an illegal pairing here, loudly — the
                // engine would drop it, and a silently vanished block cost
                // real games (issue #40).
                if !legal_blocks.get(&blocker).is_some_and(|atts| atts.contains(&attacker)) {
                    error = Some(format!(
                        "{} can't legally block {} (evasion or a blocking restriction).",
                        Self::perm_name(view, blocker), Self::perm_name(view, attacker)));
                    break;
                }
                // The same pair twice is one block, not two.
                if assignments.contains(&(blocker, attacker)) {
                    continue;
                }
                // CR 509.1b: one blocker, one attacker — refuse here, loudly,
                // like the illegal-pairing case above.
                if assignments.iter().any(|&(b, _)| b == blocker) {
                    error = Some(format!(
                        "{} can block only one attacker (CR 509.1b).",
                        Self::perm_name(view, blocker)));
                    break;
                }
                assignments.push((blocker, attacker));
            }

            // CR 509.1b: an attacker that can't be blocked by fewer than N
            // creatures makes any 1..N-blocker declaration illegal as a
            // whole. Refuse it here, loudly, like the per-pairing cases
            // above — the engine would discard the blocks and report
            // "declared no blockers", eating the blocker on nothing
            // (issue #72).
            if error.is_none() {
                for (&attacker, &min) in min_blockers {
                    let count = assignments.iter().filter(|&&(_, a)| a == attacker).count();
                    if count > 0 && count < min as usize {
                        error = Some(format!(
                            "{} can't be blocked by fewer than {} creatures \
                             (CR 509.1b) — add blockers or drop the block.",
                            Self::perm_name(view, attacker), min));
                        break;
                    }
                }
            }

            match error {
                None => return Action::DeclareBlockers { assignments },
                // In-pane, not println! over the LOG panel (#110's fix,
                // applied to the blocker prompt too).
                Some(msg) => notice = Some(format!("  {msg}")),
            }
        }
    }
}

impl CliPlayer {
    /// Interactive library search UI: full-screen card browser with type-to-filter,
    /// arrow key navigation, oracle text display, and Enter to select.
    /// Ask the human for an X value, then auto-distribute payment across
    /// pool mana (first) and then by source category (lands → rocks → dorks).
    /// Pool drains prefer colors the pool has the most of so the player's
    /// "scarce" colored mana is preserved when possible.
    /// Whether a prompt is answered in the full-screen card browser rather
    /// than as a numbered menu.
    ///
    /// The browser is for cards the player cannot otherwise see: a library
    /// search, cards looked at, a long list of card names. The size
    /// threshold — more than three cards — is deliberate there: three
    /// numbered rows read better than a search box.
    ///
    /// A card out of the player's own HAND is never that. The hand is on the
    /// screen already, and "discards two cards" is asked one card at a time,
    /// so the threshold split one decision across two widgets: Brain
    /// Weevil's first card from four in the browser, the second from three
    /// as a menu (issue #629). A hand choice is always the menu, whatever
    /// the size of the hand, so every pick of one decision looks the same.
    fn uses_card_browser(legal: &mtg_engine::engine::LegalActions) -> bool {
        let actions = &legal.actions;
        if actions.len() < 2 || !actions.iter().all(|a| matches!(a, Action::ResolveChoice { .. })) {
            return false;
        }
        if matches!(legal.resolution_prompt,
            Some(mtg_engine::state::ResolutionChoiceKind::ChooseCardFromHand { .. }))
        {
            return false;
        }
        // ChosenCard choices (library/revealed search), with an optional
        // search's decline allowed alongside — that entry used to disqualify
        // the browser and dump the most common kind of search as a flat
        // numbered list (issue #111).
        let is_decline = |a: &Action| matches!(a,
            Action::ResolveChoice { choice: mtg_engine::actions::ResolvedChoice::ChosenTarget(None) });
        let all_chosen_cards = actions.iter().all(|a| is_decline(a) || matches!(a,
            Action::ResolveChoice { choice: mtg_engine::actions::ResolvedChoice::ChosenCard(_) }));
        let card_count = actions.len() - usize::from(actions.iter().any(is_decline));
        // A long list of card NAMES is the same kind of question and
        // wants the same browser (issue #255). Kept to genuinely long
        // ones: a modal choice or a card-type choice is also `ChosenIndex`
        // and reads better as three numbered rows. And kept to prompts
        // that ARE about card names: any flat `ChosenIndex` list past
        // eight entries used to qualify, which is how a trigger-ordering
        // prompt with nine triggers turned into a card search (#325).
        let naming_cards = card_count > 8 && matches!(legal.resolution_prompt,
            Some(mtg_engine::state::ResolutionChoiceKind::ChooseCardName { .. }));
        (all_chosen_cards && card_count > 3) || naming_cards
    }

    /// The reader line of the X prompt. Both funding prompts are
    /// cancellable (#123, #290), and what cancelling abandons is named for
    /// what it is: Kessig Wolf Run's `{X}{R}{G}, {T}` is an activation, and
    /// the engine logs it as one — the prompt called it a cast (#613).
    fn x_funding_hint(max_x: u32, is_ability: bool) -> String {
        let what = if is_ability { "activation" } else { "cast" };
        format!("  X (0-{max_x}, c = cancel the {what}, or concede) = ")
    }

    /// The X plan row as at most `rows` lines of `width`, wrapped at its
    /// commas (`wrap_row`); a plan longer than that keeps its last line cut
    /// with "…", which no board has reached at four rows (#938).
    fn x_plan_lines(line: &str, width: usize, rows: usize) -> Vec<String> {
        if line.is_empty() || rows == 0 {
            return Vec::new();
        }
        let mut lines = Self::wrap_row(line, width);
        if lines.len() > rows {
            let rest = lines[rows - 1..].join(" ");
            lines.truncate(rows - 1);
            lines.push(Self::clip_closed_or_cut(&rest, width));
        }
        lines
    }

    /// The X prompt's plan row for what has been typed so far: what that X
    /// spends (`funding::describe_x_plan`), or nothing while the line is
    /// not a payable X — Enter's refusal says why (#845).
    fn x_plan_row(options: &mtg_engine::funding::FundingOptions, typed: &str) -> String {
        typed.trim().parse::<u32>().ok()
            .and_then(|x| mtg_engine::funding::describe_x_plan(options, x))
            .map(|p| format!("  {p}"))
            .unwrap_or_default()
    }

    fn prompt_x_funding(
        view: &GameView,
        options: &mtg_engine::funding::FundingOptions,
        description: &str,
        is_ability: bool,
    ) -> Action {
        begin_decision(view.you, "x-funding");
        use mtg_engine::actions::ResolvedChoice;
        use mtg_engine::types::ManaType;

        // Which values of X the sources can actually pay. The prompt used
        // to state `0-N` and accept every integer in it, then fund a
        // smaller X and say so for 900ms before the screen repainted — a
        // card gone for zero damage on a value the prompt itself offered
        // (#595). A board whose only source taps for two mana pays 0 and 2
        // and nothing between, so the set is stated and the loop refuses
        // the rest like any other input it will not honour.
        let fundable = mtg_engine::funding::fundable_x_values(options);
        let contiguous = fundable.len() as u32 == options.max_announceable_x() + 1;
        // Under the Max X line: why the sources sum to less than it (#979).
        let discount_line = mtg_engine::funding::describe_x_discount(options);
        // The frame and the funding lines, painted for the terminal as it is
        // now; returns the reader's row. A resize at this prompt used to
        // leave the frame drawn for the old width, hard-wrapped by the
        // terminal, until a keystroke (#700, #250's fix reaching every
        // reader).
        let draw = || -> (u16, u16, usize) {
            // Rendered inside the TUI frame like every other prompt: bare
            // println! landed on top of the drawn frame, colliding with the
            // log panel mid-word — "Max X = 1" read as "Max X = 13 (p0) ──"
            // — and left the stale main-phase menu on screen, so players
            // pressed Enter "to retry" and silently funded X = 0 (#56).
            // The rows drawn under the rule are reserved against the board:
            // the Max X line, the pool, one per source group, the payable
            // line, and the input, plan and refusal rows. Drawn under a plain
            // render they ran past the foot of the pane whenever the board
            // was tall (#774). The plan's rows are as many as the largest
            // X's plan wraps to, the longest: one row reserved left a tall
            // board's plan cut to one row again (#938's review).
            let (term_w, _) = terminal::size().unwrap_or((100, 30));
            let side = term_w as usize / 5;
            let col = u16::try_from(side + 1).unwrap_or(u16::MAX);
            let w = term_w as usize;
            let mid_w = if w >= Self::CARD_SEARCH_MIN_COLS { w.saturating_sub(2 * side + 2) } else { w.saturating_sub(side + 1) };
            let plan_rows = Self::x_plan_lines(
                &Self::x_plan_row(options, &options.max_announceable_x().to_string()), mid_w, usize::from(X_PLAN_ROWS)).len().max(1);
            let pool_rows = usize::from(options.pool.values().any(|n| *n > 0));
            Self::render_reserving(view, Some(description), &view.display_log,
                1 + usize::from(discount_line.is_some()) + pool_rows + options.groups.len() + usize::from(!contiguous) + 2 + plan_rows);
            let clip = |s: &str| -> String { Self::clip_closed_or_cut(s, mid_w) };
            let mut r = cursor::position().unwrap_or((0, 20)).1;
            let mut out = stdout();

            let _ = execute!(out, cursor::MoveTo(col, r),
                SetForegroundColor(Color::Yellow), SetAttribute(Attribute::Bold),
                Print(clip(&format!("  Max X = {}", options.max_announceable_x()))),
                SetAttribute(Attribute::Reset), ResetColor);
            r += 1;
            if let Some(line) = &discount_line {
                let _ = execute!(out, cursor::MoveTo(col, r),
                    Print(clip(&format!("  {line}"))));
                r += 1;
            }
            let pool_summary: Vec<String> = [
                ManaType::White, ManaType::Blue, ManaType::Black,
                ManaType::Red, ManaType::Green, ManaType::Colorless,
            ].iter().filter_map(|mt| {
                let n = options.pool.get(mt).copied().unwrap_or(0);
                if n > 0 { Some(format!("{n} {mt:?}")) } else { None }
            }).collect();
            if !pool_summary.is_empty() {
                // In letters where the names do not fit, so no kind is cut
                // (#995's review).
                let long = format!("  Pool: {}", pool_summary.join(", "));
                let line = if str_cols(&long) <= mid_w { long } else {
                    format!("  Pool: {}", [
                        ManaType::White, ManaType::Blue, ManaType::Black,
                        ManaType::Red, ManaType::Green, ManaType::Colorless,
                    ].iter().filter_map(|mt| {
                        let n = options.pool.get(mt).copied().unwrap_or(0);
                        (n > 0).then(|| format!("{n}{}", Self::mana_type_letter(*mt)))
                    }).collect::<Vec<_>>().join(" "))
                };
                let _ = execute!(out, cursor::MoveTo(col, r), Print(clip(&line)));
                r += 1;
            }
            for g in &options.groups {
                let _ = execute!(out, cursor::MoveTo(col, r),
                    Print(clip(&format!("  {} x{} ({}/tap, max {})",
                        g.name, g.source_ids.len(), g.mana_per_tap, g.max_contribution()))));
                r += 1;
            }
            if !contiguous {
                let _ = execute!(out, cursor::MoveTo(col, r),
                    SetForegroundColor(Color::Yellow),
                    Print(clip(&format!("  Payable X: {}", describe_fundable_x(&fundable)))),
                    ResetColor);
                r += 1;
            }
            let _ = execute!(out, cursor::MoveTo(col, r));
            let _ = out.flush();
            (col, r, mid_w)
        };
        let hint = Self::x_funding_hint(options.max_announceable_x(), is_ability);
        // The refusal goes on its own row and stays there while the player
        // retypes. It used to be written over the PROMPT row and slept on,
        // so the message and the prompt were never on screen together —
        // first the message and no prompt, then the prompt and no message
        // (issue #291).
        // Where the reader's row is, as last painted: the plan row under it
        // follows the frame through a resize.
        let at = std::cell::Cell::new((0u16, 0u16, 0usize));
        let paint = |notice: Option<&str>| {
            let (col, r, mid_w) = draw();
            at.set((col, r, mid_w));
            // Clear the input row before each attempt (same as the combat
            // prompts), so a rejected entry doesn't merge with the next.
            let room = x_plan_room(r);
            for row in r..=r + 1 + room {
                Self::clear_panel_row(&mut stdout(), col, row);
            }
            if let Some(msg) = notice {
                // Cut by columns and deliberately, keeping what it says to
                // do (#1020's review): a character count with no marker
                // cut "payable X: …" off the end.
                let msg = Self::notice_rows(&msg, mid_w, 1).concat();
                let _ = execute!(stdout(), cursor::MoveTo(col, r + 1 + room),
                    SetForegroundColor(Color::Red), Print(msg), ResetColor);
            }
            let _ = execute!(stdout(), cursor::MoveTo(col, r));
            let _ = stdout().flush();
        };
        // What the X being typed would tap, under the reader, before Enter
        // commits it. The prompt listed the sources and the engine chose
        // among them unseen, so a person learned which lands an X tapped
        // from the log afterwards (#845) — where a cast's row says it up
        // front: "Cast Ambush Viper (tap Forest, Swamp)".
        //
        // Wrapped, not clipped: the cut fell on the tail, and the tail is
        // the creatures, which `order_around_demands` spends last — so the
        // part a person needed (a blocker tapped) was the part hidden (#938).
        // Up to X_PLAN_ROWS rows the screen has, the notice under them.
        let plan = |typed: &str| {
            let (col, r, mid_w) = at.get();
            let room = x_plan_room(r);
            for i in 0..room {
                Self::clear_panel_row(&mut stdout(), col, r + 1 + i);
            }
            for (i, l) in Self::x_plan_lines(&Self::x_plan_row(options, typed), mid_w, usize::from(room)).iter().enumerate() {
                let _ = execute!(stdout(), cursor::MoveTo(col, r + 1 + i as u16),
                    SetForegroundColor(Color::Cyan), Print(l), ResetColor);
            }
        };
        let mut notice: Option<String> = None;
        let x: u32 = loop {
            paint(notice.as_deref());
            let input = Self::read_line_live(&hint, &|| paint(unheld(notice.as_deref())), Some(&plan));
            let input = input.trim();
            // Cancelling a spell's X prompt backs out of the whole cast —
            // the engine un-stashes it with nothing spent (issue #123).
            if input == "c" || input == "cancel" {
                return Action::ResolveChoice {
                    choice: ResolvedChoice::ChosenTarget(None),
                };
            }
            // Everywhere else in this CLI the idle key is the SAFE key;
            // bare Enter used to commit the cast for X=0, burning the card
            // on a stray keypress (issue #123). It re-prompts now — X=0 is
            // still available by typing 0.
            // The refusal names the token that was typed. This prompt
            // used to name neither it nor the parsed value, so `0x2`,
            // `2.0`, `-0` and `hello` were one sentence (issue #562).
            notice = Some(match input.parse::<u32>() {
                Ok(n) if fundable.binary_search(&n).is_ok() => break n,
                // In range and unpayable: the sources cannot sum to it, so
                // say which values they can. This used to be accepted,
                // funded lower and committed (#595).
                Ok(n) if n <= options.max_announceable_x() => format!(
                    "  X = {n} is not payable with these sources — payable X: {}.",
                    describe_fundable_x(&fundable)),
                _ if input.is_empty() => "  Enter a value for X.".to_string(),
                _ => format!("  Invalid input '{}' — enter an integer between 0 and {}.",
                    quote_input(input), options.max_announceable_x()),
            });
        };

        // Distribute X: drain from pool (larger color buckets first), then
        // tap sources in whole-ability steps. Shared with the fuzzer seat,
        // which had no allocation of its own and answered every X prompt
        // with the whole board (#564).
        //
        // `x` came out of `fundable`, so the allocation is exact and there
        // is no shortfall to announce — which is why the "could not
        // allocate final N mana" line and the 900ms sleep behind it are
        // gone. The player is told before they commit, not after (#595).
        let (response, remaining) = mtg_engine::funding::allocate_for_x(options, x);
        debug_assert_eq!(remaining, 0, "the prompt offered an X it cannot fund: {x}");
        Action::ResolveChoice { choice: ResolvedChoice::XFunding(response) }
    }

    /// Choose the targets for an "up to N" slot (CR 601.2c).
    ///
    /// The same marking screen as every other "choose some of these", and
    /// `c` abandons the cast: nothing has been paid — the spell is still in
    /// its origin zone — so backing out here costs nothing (#123, #262).
    fn prompt_target_set(
        view: &GameView,
        options: &[mtg_engine::actions::Target],
        fixed: &[mtg_engine::actions::Target],
        min: usize,
        max: usize,
        description: &str,
    ) -> Action {
        begin_decision(view.you, "target-set");
        use mtg_engine::actions::{ResolvedChoice, Target};
        let label = |t: &Target| match t {
            Target::Object(id) => Self::target_label(view, *id),
            Target::Player(pid) => if *pid == view.you { "You".into() } else { "Opponent".into() },
            Target::Illegal => "(illegal)".into(),
        };
        let rows = Self::target_set_rows(view, options);
        let pick = SetPick {
            title: Self::target_set_title(description),
            question: Self::target_set_question(
                &fixed.iter().map(&label).collect::<Vec<_>>(), min, max, options.len()),
            rows,
            min,
            max,
            cancel: Some("cancel the cast"),
        };
        match Self::pick_set(view, &pick) {
            Some(ks) => Action::ResolveChoice {
                choice: ResolvedChoice::ChosenTargetSet(ks.into_iter().map(|k| options[k].clone()).collect()),
            },
            None => Action::ResolveChoice { choice: ResolvedChoice::CancelCast },
        }
    }

    /// The rows a target-set screen offers, each carrying the object it
    /// names so two that read the same can be told apart (#136, #512).
    ///
    /// A player target has no object and needs none: "You" and "Opponent"
    /// are already distinct.
    fn target_set_rows(view: &GameView, options: &[mtg_engine::actions::Target]) -> Vec<MenuLabel> {
        use mtg_engine::actions::Target;
        options.iter().map(|t| MenuLabel {
            text: match t {
                Target::Object(id) => Self::target_label(view, *id),
                Target::Player(pid) => if *pid == view.you { "You".into() } else { "Opponent".into() },
                Target::Illegal => "(illegal)".into(),
            },
            ids: match t {
                Target::Object(id) => vec![id.0],
                _ => Vec::new(),
            },
            anchors: Vec::new(),
        }).collect()
    }

    /// The rows a pile-division screen offers. Every row is a permanent, and
    /// two permanents that read the same are not the same permanent (#512).
    fn pile_division_rows(view: &GameView, permanents: &[mtg_engine::ids::ObjectId])
        -> Vec<MenuLabel>
    {
        permanents.iter()
            .map(|id| MenuLabel { text: Self::perm_name(view, *id), ids: vec![id.0], anchors: Vec::new() })
            .collect()
    }

    /// A target object as the pane that holds it writes it: a card in a
    /// graveyard or hand with its cost and P/T, a permanent by name. A
    /// graveyard card says whose graveyard, as a permanent says whose it is.
    fn target_label(view: &GameView, id: mtg_engine::ids::ObjectId) -> String {
        let card = view.your_hand.iter().find(|c| c.object_id == id).map(|c| (c, None))
            .or_else(|| Self::graveyard_owner(view, id).map(|(c, tag)| (c, Some(tag))));
        match card {
            Some((c, tag)) => {
                let cost = c.cost.as_ref().map(|mc| format!(" {mc}")).unwrap_or_default();
                let pt = match (c.power, c.toughness) {
                    (Some(p), Some(t)) => format!(" {p}/{t}"),
                    _ => String::new(),
                };
                let tag = tag.map(|t| format!(" ({t})")).unwrap_or_default();
                format!("{}{}{}{tag}", c.name, cost, pt)
            }
            None => Self::perm_name(view, id),
        }
    }

    /// A graveyard card and which graveyard it is in, as a row tag. The
    /// graveyard pane lists cards under "Your graveyard" / "Opponent's
    /// graveyard" with no ids, so a target row told apart only by `(#12)`
    /// and `(#64)` could not be matched to either (issue #669): Purify the
    /// Grave could exile your own flashback card for the opponent's.
    fn graveyard_owner(view: &GameView, id: ObjectId) -> Option<(&mtg_engine::view::CardView, &'static str)> {
        view.graveyards.iter().find_map(|(owner, cards)| cards.iter()
            .find(|c| c.object_id == id)
            .map(|c| (c, if *owner == view.you { "your graveyard" } else { "opp graveyard" })))
    }

    /// Divide the permanents into two piles (Liliana of the Veil's -6).
    ///
    /// The same marking screen as every other "choose some of these": what
    /// is marked is pile 1, what is not is pile 2. The engine never
    /// enumerated the 2^N subsets here (issue #142) and the screen does not
    /// either.
    fn prompt_pile_division(
        view: &GameView,
        permanents: &[mtg_engine::ids::ObjectId],
        description: &str,
    ) -> Action {
        begin_decision(view.you, "pile-division");
        use mtg_engine::actions::ResolvedChoice;
        let rows = Self::pile_division_rows(view, permanents);
        let (title, detail) = Self::rule_title(description, 60);
        let pick = SetPick {
            title,
            question: Self::question_after(detail,
                &format!("Mark the permanents for pile A; the {} you leave form pile B.",
                    if permanents.len() == 1 { "one" } else { "rest" })),
            rows,
            min: 0,
            max: permanents.len(),
            cancel: None,
        };
        let chosen = Self::pick_set(view, &pick).unwrap_or_default();
        Action::ResolveChoice {
            choice: ResolvedChoice::ChosenSubset(chosen.into_iter().map(|k| permanents[k]).collect()),
        }
    }



    /// Ask the human which graveyard cards to exile as an additional cost.
    ///
    /// The same marking screen as every other "choose some of these"
    /// question. `c` abandons the whole cast: nothing has been paid at this
    /// point — the spell is still in its origin zone with
    /// `pending_spell_cast` set — and everywhere else in this CLI the idle
    /// key is the SAFE key (#123). It used to commit on Enter, burning
    /// Harvest Pyre for X=0 or silently exiling `options[0]` for a
    /// fixed-count cost, from a card the player never chose (issue #262);
    /// here Enter is refused until the count is right.
    /// Graveyard cards as the graveyard panel writes them.
    ///
    /// Cost and P/T, not names only — Corpse Lunge's damage IS the exiled
    /// card's power, and the picker used to show neither (issue #132).
    fn graveyard_card_rows(view: &GameView, options: &[mtg_engine::ids::ObjectId]) -> Vec<String> {
        options.iter().map(|id| {
            view.graveyards.iter().flat_map(|(_, cards)| cards.iter())
                .find(|c| c.object_id == *id)
                .map(|c| {
                    let cost = c.cost.as_ref().map(|mc| format!(" {mc}")).unwrap_or_default();
                    let pt = match (c.power, c.toughness) {
                        (Some(p), Some(t)) => format!(" {p}/{t}"),
                        _ => String::new(),
                    };
                    format!("{}{}{}", c.name, cost, pt)
                })
                .unwrap_or_else(|| Self::perm_name(view, *id))
        }).collect()
    }

    /// A set of objects chosen while something resolves — Curse of
    /// Oblivion's two cards out of a graveyard.
    ///
    /// The same marking screen, with no cancel: this is an effect resolving,
    /// not a cast being assembled, so there is nothing to back out of and
    /// nothing has been paid to get back.
    fn prompt_object_set(
        view: &GameView,
        options: &[mtg_engine::ids::ObjectId],
        min: usize,
        max: usize,
        description: &str,
        cost: bool,
    ) -> Action {
        begin_decision(view.you, "object-set");
        use mtg_engine::actions::ResolvedChoice;
        // The creatures an activation's cost taps (#670) are on the
        // battlefield, and two copies of one creature are told apart by id;
        // the rest of this screen's uses are graveyard cards.
        let rows: Vec<MenuLabel> = if cost {
            options.iter().map(|&id| MenuLabel::plain(format!("{} — #{}", Self::perm_name(view, id), id.0))).collect()
        } else {
            Self::graveyard_card_rows(view, options).into_iter().map(MenuLabel::plain).collect()
        };
        let pick = SetPick {
            title: Self::prompt_source_name(description),
            question: Self::set_question(min, max, options.len(),
                if cost { "creatures below to tap — part of the cost" } else { "cards below" }),
            rows,
            min,
            max,
            // A cost is still being assembled, so nothing is paid yet and
            // backing out is free; an effect resolving has no way back.
            cancel: cost.then_some("cancel the activation"),
        };
        match Self::pick_set(view, &pick) {
            Some(ks) => Action::ResolveChoice {
                choice: ResolvedChoice::ChosenObjectSet(ks.into_iter().map(|k| options[k]).collect()),
            },
            // `pick_set` returns `None` only where a cancel was offered.
            None => Action::ResolveChoice { choice: ResolvedChoice::CancelCast },
        }
    }

    fn prompt_exile_from_graveyard(
        view: &GameView,
        options: &[mtg_engine::ids::ObjectId],
        min: usize,
        max: usize,
        description: &str,
    ) -> Action {
        begin_decision(view.you, "exile-from-graveyard");
        use mtg_engine::actions::ResolvedChoice;
        let rows: Vec<MenuLabel> = Self::graveyard_card_rows(view, options)
            .into_iter().map(MenuLabel::plain).collect();
        let (title, detail) = Self::rule_title(description, 60);
        let pick = SetPick {
            title,
            question: Self::question_after(detail,
                &Self::set_question(min, max, options.len(), "cards below to exile")),
            rows,
            min,
            max,
            cancel: Some("cancel the cast"),
        };
        match Self::pick_set(view, &pick) {
            Some(ks) => Action::ResolveChoice {
                choice: ResolvedChoice::ChosenExileSet(ks.into_iter().map(|k| options[k]).collect()),
            },
            None => Action::ResolveChoice { choice: ResolvedChoice::CancelCast },
        }
    }

    /// The one-screen ordering prompt (issue #325): every item being ordered,
    /// numbered, with everything known about it; the stack it is going onto;
    /// and one line of input — the numbers in the order chosen.
    ///
    /// The screen takes the whole terminal, so the board, the stack, the
    /// graveyards, the exile zone, the log and the deck are one key away and
    /// the prompt is redrawn when the pane closes. Enter alone keeps the
    /// order as listed. The body pages with `m`/`p` when it is taller than
    /// the terminal, and no row on it is ever clipped.
    fn prompt_ordering(view: &GameView, prompt: &OrderingPrompt) -> Action {
        begin_decision(view.you, "ordering");
        let n = prompt.options.len();
        let rows = Self::ordering_rows(view, prompt);
        let mut notice: Option<String> = None;
        let mut offset = 0usize;
        loop {
            // The page a resize redraws is the page m/p turn (#780).
            let page = std::cell::Cell::new(
                Self::draw_ordering_screen(view, prompt, &rows, notice.take().as_deref(), offset));
            let redraw = || page.set(Self::draw_ordering_screen(view, prompt, &rows, None, offset));
            let input = Self::read_line_redrawing("  Order> ", &redraw);
            let page = page.get();
            match Self::parse_order_input(&input, n) {
                OrderInput::Order(order) => {
                    return Action::ResolveChoice {
                        choice: mtg_engine::actions::ResolvedChoice::ChosenOrder(order),
                    };
                }
                OrderInput::Pane(c) => match c {
                    's' => Self::show_stack(view),
                    'i' => Self::show_battlefield_inspector(view),
                    'g' => Self::show_graveyards(view),
                    'e' => Self::show_exile(view),
                    'l' => Self::show_log(&view.display_log),
                    _ => Self::show_deck_browser(view),
                },
                OrderInput::NextPage => offset = page.next_offset(),
                OrderInput::PrevPage => offset = page.prev_offset(),
                OrderInput::Invalid(why) => notice = Some(why),
            }
        }
    }

    /// Divide combat damage: how much of what is left goes to one blocker
    /// (CR 510.1c, #637).
    ///
    /// The board stays on screen under the question, and the question is a
    /// number in a stated range. Enter alone assigns lethal, or all that is
    /// left where that is less: the division the engine makes when nobody
    /// is asked, and the ordinary play. The hint says which, which is what
    /// makes Enter safe here (#123). The frame repaints on a resize like
    /// every other reader (#250).
    fn prompt_damage_amount(view: &GameView, description: &str, min: u32, max: u32, lethal: u32,
                            options: &[String]) -> Action {
        begin_decision(view.you, "damage-division");
        let hint = Self::amount_hint(min, max, lethal);
        let mut notice: Option<String> = None;
        loop {
            let draw = |notice: Option<&str>| {
                Self::render_reserving(view, Some(description), &view.display_log, 2);
                let w = Self::term_width();
                let col = Self::middle_panel_col();
                let r = cursor::position().unwrap_or((0, 20)).1;
                let mut out = stdout();
                Self::clear_mid_from(&mut out, r);
                if let Some(msg) = notice {
                    let shown = Self::notice_rows(msg, Self::middle_panel_width_at(w), 1).concat();
                    let _ = execute!(out, cursor::MoveTo(col, r + 1),
                        SetForegroundColor(Color::Red), Print(shown), ResetColor);
                }
                let _ = execute!(out, cursor::MoveTo(col, r));
                let _ = out.flush();
            };
            let shown = notice.take();
            draw(shown.as_deref());
            let input = Self::read_line_redrawing(&hint, &|| draw(unheld(shown.as_deref())));
            match Self::parse_amount_input(&input, min, max, lethal) {
                AmountInput::Amount(a) => return Self::amount_choice(a, min, options),
                AmountInput::Pane(c) => match c {
                    's' => Self::show_stack(view),
                    'i' => Self::show_battlefield_inspector(view),
                    'g' => Self::show_graveyards(view),
                    'e' => Self::show_exile(view),
                    'l' => Self::show_log(&view.display_log),
                    _ => Self::show_deck_browser(view),
                },
                AmountInput::Invalid(why) => notice = Some(why),
            }
        }
    }

    /// An amount as the engine's answer: the options are one per amount
    /// from `min`, so the amount `a` is the option `a - min`.
    fn amount_choice(a: u32, min: u32, options: &[String]) -> Action {
        let index = (a - min) as usize;
        Action::ResolveChoice {
            choice: mtg_engine::actions::ResolvedChoice::ChosenIndex(
                index, options.get(index).cloned().unwrap_or_default()),
        }
    }

    /// The line a combat damage amount is typed on: the range, and what
    /// Enter alone assigns.
    fn amount_hint(min: u32, max: u32, lethal: u32) -> String {
        let on_enter = mtg_engine::combat::default_assignment(min, max, lethal);
        let what = if on_enter >= lethal { "lethal" } else { "all that is left" };
        format!("  Amount {min}-{max} (Enter = {on_enter}, {what}; or concede)> ")
    }

    /// One line of input at the combat damage division prompt, read. A
    /// number from `min` to `max`; Enter alone is what the hint says it is,
    /// lethal or all that is left where that is less; the pane keys are the
    /// usual letters. Anything else is refused by name.
    fn parse_amount_input(input: &str, min: u32, max: u32, lethal: u32) -> AmountInput {
        let t = input.trim();
        if t.is_empty() {
            return AmountInput::Amount(mtg_engine::combat::default_assignment(min, max, lethal));
        }
        if let "s" | "i" | "g" | "e" | "l" | "d" = t {
            return AmountInput::Pane(t.chars().next().unwrap_or('s'));
        }
        match t.parse::<u32>() {
            Ok(a) if (min..=max).contains(&a) => AmountInput::Amount(a),
            // Only a trampler's last blocker has a least above none.
            Ok(a) if a < min => AmountInput::Invalid(format!(
                "  {} is less than lethal — at least {min} must go to this blocker (CR 702.19b)",
                refused_number(t, a as usize))),
            Ok(a) => AmountInput::Invalid(format!(
                "  {} is more than is left — at most {max}", refused_number(t, a as usize))),
            // Digits too many to read are more than is left, as the page
            // reads them (#1017's review).
            Err(_) if t.bytes().all(|b| b.is_ascii_digit()) => AmountInput::Invalid(format!(
                "  '{}' is more than is left — at most {max}", quote_input(t))),
            Err(_) => AmountInput::Invalid(format!(
                "  '{}' is not a number — enter an amount from {min} to {max}", quote_input(t))),
        }
    }

    /// One line of input at the ordering prompt, read.
    ///
    /// The numbers, in any spacing, commas allowed, are the order; every
    /// index exactly once. An empty line keeps the listed order — the
    /// screen says so, which is what makes Enter safe here (#76, #123).
    /// The pane keys and the pagers are the same letters as everywhere else.
    fn parse_order_input(input: &str, n: usize) -> OrderInput {
        let t = input.trim();
        if t.is_empty() {
            return OrderInput::Order((0..n).collect());
        }
        match t {
            "s" | "i" | "g" | "e" | "l" | "d" => return OrderInput::Pane(t.chars().next().unwrap_or('s')),
            "m" => return OrderInput::NextPage,
            "p" => return OrderInput::PrevPage,
            _ => {}
        }
        let mut order = Vec::with_capacity(n);
        for tok in t.split(|c: char| c.is_whitespace() || c == ',').filter(|s| !s.is_empty()) {
            let Ok(k) = tok.parse::<usize>() else {
                // Out of range, not "not a number" (#1017's review).
                if tok.bytes().all(|b| b.is_ascii_digit()) {
                    return OrderInput::Invalid(format!("'{}' is out of range — the entries are numbered 0-{}",
                        quote_input(tok), n.saturating_sub(1)));
                }
                return OrderInput::Invalid(format!(
                    "'{}' is not a number — type the indices in order, e.g. \"2 0 1\"", quote_input(tok)));
            };
            if k >= n {
                return OrderInput::Invalid(format!("{} is out of range — the entries are numbered 0-{}",
                    refused_number(tok, k), n.saturating_sub(1)));
            }
            if order.contains(&k) {
                return OrderInput::Invalid(format!("{} is listed twice — each entry goes in the order exactly once",
                    refused_number(tok, k)));
            }
            order.push(k);
        }
        let missing: Vec<String> = (0..n).filter(|k| !order.contains(k)).map(|k| k.to_string()).collect();
        if !missing.is_empty() {
            return OrderInput::Invalid(format!(
                "every entry needs a place: missing {}", missing.join(", ")));
        }
        OrderInput::Order(order)
    }


    /// Choose a SET of cards by marking them (issue #360).
    ///
    /// The mulligan bottoming and the cleanup discard used to be offered as
    /// one menu row per subset: "bottom 3 of 7" is 35 rows of `Bottom A, B,
    /// C`, read as a combination lock, and at 100 columns fourteen of them
    /// printed as the same five lines. What a player is doing is marking
    /// cards, so that is what the screen does — every card in hand, its
    /// mark, and a number to toggle it.
    ///
    /// The prompt is asked in the frame's prompt pane like every other
    /// question, with the board, the stack, the log and the CARDS pane on
    /// screen around it, and the graveyards, exile and the deck a pane key
    /// away, the prompt redrawn when the pane closes. Enter confirms, and only
    /// when the count is right: there is no way to answer this by accident,
    /// which at a mandatory irreversible choice is the point (#123, #262).
    fn prompt_card_set(view: &GameView, prompt: &mtg_engine::actions::SetPrompt, title: &str) -> Action {
        begin_decision(view.you, "card-set");
        // Two copies of a card in hand are interchangeable, so these rows
        // carry no ids and `menu_row_texts` leaves them alike (#54).
        let rows: Vec<MenuLabel> = prompt.options.iter()
            .map(|id| MenuLabel::plain(Self::hand_card_label(view, *id))).collect();
        let pick = SetPick {
            title: title.trim().to_string(),
            question: Self::set_question(prompt.min, prompt.max, prompt.options.len(), "below"),
            rows,
            min: prompt.min,
            max: prompt.max,
            cancel: None,
        };
        match Self::pick_set(view, &pick) {
            Some(ks) => prompt.answer(ks.into_iter().map(|k| prompt.options[k]).collect()),
            // `cancel: None` means the loop never returns one.
            None => unreachable!("a card-set prompt with no cancel was cancelled"),
        }
    }

    /// The line that says how many to mark.
    /// A rule's remainder, prefixed to a screen's own question.
    ///
    /// `rule_title` splits a long description into a heading and the rest,
    /// and the rest is a sentence of card text. Joining it to the question
    /// with a bare space ran the two together (issue #575):
    ///
    /// ```text
    /// choose exactly 1 creature to exile from your graveyard Mark 1 of the 1 cards below to exile.
    /// ```
    ///
    /// The remainder ends a sentence before the question starts, whatever
    /// punctuation it arrived with.
    fn question_after(detail: Option<String>, question: &str) -> String {
        let Some(detail) = detail else { return question.to_string() };
        let detail = detail.trim_end_matches(|c: char| c.is_whitespace() || c == ',');
        if detail.is_empty() {
            return question.to_string();
        }
        if detail.ends_with(['.', '!', '?', ':', ';']) {
            format!("{detail} {question}")
        } else {
            format!("{detail}. {question}")
        }
    }

    fn set_question(min: usize, max: usize, n: usize, what: &str) -> String {
        if min == max {
            format!("Mark {min} of the {n} {what}.")
        } else if min == 0 {
            format!("Mark up to {max} of the {n} {what}.")
        } else {
            format!("Mark between {min} and {max} of the {n} {what}.")
        }
    }

    /// Whether a set screen has exactly one answer: it demands a count, and
    /// that count is every row it lists.
    ///
    /// Not the same as "one row". An "up to one" with a single option has
    /// two answers — that row, or nothing — and marking none is a real cast
    /// (CR 601.2c), so it must not be decided for the player.
    fn set_is_forced(min: usize, max: usize, rows: usize) -> bool {
        min == max && min == rows && rows > 0
    }

    /// The heading at a target-set prompt.
    ///
    /// Every other marking screen is headed by a short upper-case line
    /// naming the action — "DISCARD 1 CARD", "BOTTOM 2 CARDS AFTER
    /// MULLIGAN" — and this one is headed the same way. The engine's
    /// description is "<card>: choose up to N targets", whose second half
    /// the question line below says better, against the real row count.
    fn target_set_title(description: &str) -> String {
        format!("CHOOSE TARGETS FOR {}", Self::prompt_source_name(description))
    }

    /// The source named at the head of an engine prompt description, in the
    /// upper case every marking screen's heading is written in.
    ///
    /// The descriptions read "<source>: <what to do>", and the second half
    /// is what the question line below says better — against the rows
    /// actually offered rather than against the effect's own wording.
    fn prompt_source_name(description: &str) -> String {
        description.split_once(": ")
            .map_or(description, |(head, _)| head)
            .trim()
            .to_uppercase()
    }

    /// The question at a target-set prompt.
    ///
    /// A slot with something already named in front of it is the second half
    /// of a question — Memory's Journey names a player and then asks for
    /// cards from THEIR graveyard, and which player that is decides what the
    /// rows even are. Say it, or the list has no context.
    ///
    /// The engine's own description says "choose up to N" too, and is not
    /// repeated here: [`set_question`](Self::set_question) says the same
    /// thing against the actual row count.
    fn target_set_question(already: &[String], min: usize, max: usize, n: usize) -> String {
        let prefix = if already.is_empty() {
            String::new()
        } else {
            format!("Targeting {}. ", already.join(", "))
        };
        format!("{prefix}{}", Self::set_question(min, max, n, "targets below"))
    }

    /// A card in hand as the hand panel writes it.
    fn hand_card_label(view: &GameView, id: mtg_engine::ids::ObjectId) -> String {
        view.your_hand.iter().find(|c| c.object_id == id)
            .map(|c| {
                let cost = c.cost.as_ref().map(|mc| format!(" {mc}")).unwrap_or_default();
                let pt = match (c.power, c.toughness) {
                    (Some(p), Some(t)) => format!(" {p}/{t}"),
                    _ => String::new(),
                };
                format!("{}{}{}", c.name, cost, pt)
            })
            .unwrap_or_else(|| Self::perm_name(view, id))
    }

    /// The one screen for "choose some of these": mark what you want.
    ///
    /// Every such question in the game comes here — the mulligan bottoming,
    /// the cleanup discard, an exile cost, a pile division, a spell's "up to
    /// N targets" — because they are all the same interaction and none of
    /// them is a menu. Returns the indices marked, or `None` when the player
    /// abandoned a choice that may be abandoned.
    fn pick_set(view: &GameView, pick: &SetPick) -> Option<Vec<usize>> {
        // A screen that demands every row it lists has one answer, and
        // making the player type it out is busywork: Prey Upon with one
        // creature a side asks two questions with one option each. Start
        // them marked, so the screen still SHOWS what is about to be
        // targeted (#254) and Enter agrees with it.
        let forced = Self::set_is_forced(pick.min, pick.max, pick.rows.len());
        let mut marked: Vec<bool> = vec![forced; pick.rows.len()];
        // Whether the player has touched the selection at all. Where an
        // empty answer is legal — Harvest Pyre exiling nothing, X=0 — the
        // idle key would otherwise COMMIT it, which is issue #262: the safe
        // key must not be an answer. Marking nothing on purpose is `n`.
        // A forced set is not that case: there is nothing else to say.
        let mut touched = forced;
        let mut notice: Option<String> = None;
        let mut offset = 0usize;
        loop {
            // The page a resize redraws is the page m/p turn (#780).
            let page = std::cell::RefCell::new(
                Self::draw_set_screen(view, pick, &marked, notice.take().as_deref(), offset));
            let redraw = || { *page.borrow_mut() = Self::draw_set_screen(view, pick, &marked, None, offset); };
            let input = Self::read_line_redrawing("  Mark> ", &redraw);
            let page = page.take();
            match Self::parse_card_set_input(&input, pick.rows.len(), pick.cancel.is_some()) {
                SetInput::Toggle(ks) => {
                    touched = true;
                    for k in ks {
                        marked[k] = !marked[k];
                    }
                }
                // Only where every row is an answer the screen can take: on
                // "discard 1 of 8" `a` could lead only to a refusal (#997).
                SetInput::All if !Self::set_takes_all(pick) => notice = Some(Self::all_refused(pick.rows.len(), pick.min, pick.max)),
                SetInput::All => { touched = true; marked.iter_mut().for_each(|m| *m = true); }
                SetInput::None => { touched = true; marked.iter_mut().for_each(|m| *m = false); }
                SetInput::Cancel => return None,
                SetInput::Confirm => {
                    let chosen: Vec<usize> = marked.iter().enumerate()
                        .filter(|(_, m)| **m).map(|(i, _)| i).collect();
                    if chosen.len() < pick.min || chosen.len() > pick.max {
                        notice = Some(Self::set_count_error(chosen.len(), pick.min, pick.max));
                        continue;
                    }
                    if chosen.is_empty() && !touched {
                        notice = Some(SET_NOTHING_MARKED.to_string());
                        continue;
                    }
                    return Some(chosen);
                }
                SetInput::Pane(c) => match c {
                    's' => Self::show_stack(view),
                    'i' => Self::show_battlefield_inspector(view),
                    'g' => Self::show_graveyards(view),
                    'e' => Self::show_exile(view),
                    'l' => Self::show_log(&view.display_log),
                    _ => Self::show_deck_browser(view),
                },
                SetInput::NextPage => offset = Self::next_menu_offset(page.offset, page.shown, pick.rows.len()),
                SetInput::PrevPage => offset = Self::prev_menu_offset_lines(
                    &page.heights, page.avail, page.offset, page.marker_h),
                SetInput::Invalid(why) => notice = Some(why),
            }
        }
    }

    /// Whether marking every row is an answer this screen can take, so
    /// `a` is offered and accepted (#997).
    fn set_takes_all(pick: &SetPick) -> bool {
        pick.max >= pick.rows.len()
    }

    /// The attack prompt's line. Where a creature must attack, attacking
    /// with none is refused, so "none" is not offered as an answer (#1002's
    /// sibling, found by its propagation review).
    fn attack_prompt(forced: bool) -> &'static str {
        if forced { "  Attack (numbers/all)> " } else { "  Attack (numbers/all/none, enter=none)> " }
    }

    /// How to answer a set screen: `SET_HOW_TO`, without `[a=all]` where
    /// marking every row cannot be an answer, and with the cancel key where
    /// the choice can be abandoned.
    fn set_how_to(pick: &SetPick) -> String {
        let mut how = if Self::set_takes_all(pick) {
            SET_HOW_TO.to_string()
        } else {
            SET_HOW_TO.replace("[a=all] ", "")
        };
        // `n` unmarks every row. Where nothing marked is no answer ("Mark 2
        // of the 6 cards below") it is a way to start over, not "none" (#1002).
        if pick.min > 0 {
            how = how.replace("[n=none]", "[n=clear]");
        }
        match pick.cancel {
            Some(label) => format!("{how} [c={label}]"),
            None => how,
        }
    }

    /// The count line over a set screen's rows. Past the most the screen
    /// takes it says by how much, rather than "8 of 1 marked" (#997).
    fn set_count_line(chosen: usize, of: usize) -> String {
        if chosen > of {
            format!("  {chosen} marked — {} more than the {of} this takes", chosen - of)
        } else {
            format!("  {chosen} of {of} marked")
        }
    }

    /// Why a confirmed selection was refused, in the terms the screen asks
    /// in: an exact count, a ceiling, or a range.
    /// Why `a` is refused on a screen that takes fewer than all its rows
    /// (#997), in the count the screen asks for: "at most 3" read wrong on
    /// a screen that takes exactly 3, the mulligan's bottom among them
    /// (CR 103.5), whose heading and Confirm both say "exactly" (#1016).
    fn all_refused(rows: usize, min: usize, max: usize) -> String {
        let takes = if min == max { format!("exactly {max}") }
            else if min == 0 { format!("at most {max}") }
            else { format!("between {min} and {max}") };
        format!("a marks all {rows} — this takes {takes}; mark the ones you want")
    }

    fn set_count_error(have: usize, min: usize, max: usize) -> String {
        let card = |n: usize| if n == 1 { "card" } else { "cards" };
        if min == max {
            format!("{have} marked — mark exactly {min} {}", card(min))
        } else if min == 0 {
            format!("{have} marked — mark at most {max} {}", card(max))
        } else {
            format!("{have} marked — mark between {min} and {max} cards")
        }
    }

    /// Draw the set prompt in the frame's prompt pane and return the page
    /// of rows it drew.
    ///
    /// Under the board and beside the stack, the log and the CARDS pane,
    /// where every other question is asked. It used to take the whole
    /// terminal: the board, the stack and the card text a player marks
    /// cards AGAINST were a pane key away instead of on screen, and the
    /// bottoming after a mulligan — the first thing a new player sees —
    /// looked nothing like the game around it. The rows page like the
    /// action menu, measured in the lines they take once wrapped (#318),
    /// and the board above gives up the rows the prompt needs (#352).
    fn draw_set_screen(view: &GameView, pick: &SetPick, marked: &[bool], notice: Option<&str>,
                       offset: usize) -> MenuPage {
        let panel_w = Self::middle_panel_width_at(Self::term_width());
        let col = Self::middle_panel_col();
        let chosen = marked.iter().filter(|m| **m).count();
        let of = if pick.min == pick.max { pick.min } else { pick.max };

        // What the pane says above the rows: the question and the count.
        let mut header: Vec<(bool, String)> = Self::wrap_indented(&format!("  {}", pick.question), panel_w)
            .into_iter().map(|l| (false, l)).collect();
        // Wrapped as the question above it is: "8 marked — 7 more than the
        // 1 this takes" is 41 columns (#963's review).
        header.extend(Self::wrap_indented(&Self::set_count_line(chosen, of), panel_w)
            .into_iter().map(|l| (true, l)));
        // And below them: how to answer, then the input row.
        let how_to = Self::set_how_to(pick);
        let marker_h = Self::marker_lines(pick.rows.len().saturating_sub(1), MENU_PAGE_KEYS, panel_w);

        // The frame, with the rule and any refusal under it, reserving the
        // header, at least one row, the marker and the furniture below.
        let idx_w = pick.rows.len().saturating_sub(1).to_string().chars().count();
        let plen = 8 + idx_w; // "  [x] " + index + ": "
        let rows: Vec<Vec<String>> = Self::menu_row_texts(&pick.rows).iter()
            .map(|row| Self::wrap_row(row, panel_w.saturating_sub(plen).max(10)))
            .collect();
        // At least the tallest row, in lines: a page holds a row whole (#775).
        let heights: Vec<usize> = rows.iter().map(|r| r.len().max(1)).collect();
        let floor = Self::list_floor_lines(&heights, Self::term_height());
        let list_res = Self::list_reservation(&heights, floor, marker_h);
        // Folded before the frame's status rows are covered (#960).
        let hint_lines = Self::fit_hint(&how_to, panel_w, Self::term_height(),
            Self::title_rows(Some(&pick.title), notice, panel_w) + header.len() + list_res + 1);
        let reserved = hint_lines.len() + 1;
        Self::render_paged_noticed(view, None, Some(&pick.title), notice, &view.display_log, "", None, 0,
            header.len() + list_res + reserved);
        let mut out = stdout();
        let mut r = cursor::position().unwrap_or((0, 20)).1;
        let h = terminal::size().map_or(30, |(_, h)| h as usize);
        Self::clear_mid_from(&mut out, r);
        for (bold, line) in &header {
            let _ = execute!(out, cursor::MoveTo(col, r));
            if *bold {
                let _ = execute!(out, SetAttribute(Attribute::Bold), Print(line), SetAttribute(Attribute::Reset));
            } else {
                Self::print_with_mana(&mut out, line, None);
            }
            r += 1;
        }

        // The rows: "  [x] 3: Forest", wrapped under a hanging indent so
        // the text of every row and every continuation line starts in the
        // same column.
        let avail = h.saturating_sub(r as usize + reserved).max(floor);
        let (offset, shown, paged) = Self::menu_page_lines(&heights, avail, offset, marker_h);
        let indent = " ".repeat(plen);
        'rows: for (i, lines) in rows.iter().enumerate().skip(offset).take(shown) {
            let mark = if marked.get(i).copied().unwrap_or(false) { "[x]" } else { "[ ]" };
            for (k, line) in lines.iter().enumerate() {
                if r as usize >= h { break 'rows; }
                let _ = execute!(out, cursor::MoveTo(col, r));
                if k == 0 {
                    let _ = execute!(out, SetAttribute(Attribute::Bold),
                        Print(format!("  {mark} {i:>idx_w$}")), SetAttribute(Attribute::Reset), Print(": "));
                } else {
                    let _ = execute!(out, Print(&indent));
                }
                Self::print_action_label(&mut out, line);
                r += 1;
            }
        }
        if paged {
            let marker = Self::page_marker(offset, shown, pick.rows.len() - 1, MENU_PAGE_KEYS);
            for line in Self::wrap_indented(&marker, panel_w) {
                if r as usize >= h { break; }
                let _ = execute!(out, cursor::MoveTo(col, r),
                    SetAttribute(Attribute::Dim), Print(&line), SetAttribute(Attribute::Reset));
                r += 1;
            }
        }
        for line in &hint_lines {
            if r as usize >= h { break; }
            let _ = execute!(out, cursor::MoveTo(col, r),
                SetAttribute(Attribute::Dim), Print(line), SetAttribute(Attribute::Reset));
            r += 1;
        }
        let _ = execute!(out, cursor::MoveTo(col, r));
        let _ = out.flush();
        MenuPage { offset, shown, avail, marker_h, heights }
    }

    /// One line of input at a card-set prompt, read.
    ///
    /// Numbers toggle; `a`/`n` mark all or none; an empty line confirms,
    /// and is refused unless the count is right. The pane keys and the
    /// pagers are the same letters as everywhere else.
    fn parse_card_set_input(input: &str, n: usize, can_cancel: bool) -> SetInput {
        let t = input.trim();
        if t.is_empty() {
            return SetInput::Confirm;
        }
        if can_cancel && matches!(t, "c" | "cancel") {
            return SetInput::Cancel;
        }
        match t {
            "s" | "i" | "g" | "e" | "l" | "d" => return SetInput::Pane(t.chars().next().unwrap_or('s')),
            "m" => return SetInput::NextPage,
            "p" => return SetInput::PrevPage,
            "a" | "all" => return SetInput::All,
            "n" | "none" => return SetInput::None,
            _ => {}
        }
        let mut ks = Vec::new();
        for tok in t.split(|c: char| c.is_whitespace() || c == ',').filter(|s| !s.is_empty()) {
            let Ok(k) = tok.parse::<usize>() else {
                // A number too long to read is a number out of range, as
                // the other prompts say, not "not a number" (#1017).
                if tok.bytes().all(|b| b.is_ascii_digit()) {
                    return SetInput::Invalid(format!("'{}' is out of range — the cards are numbered 0-{}",
                        quote_input(tok), n.saturating_sub(1)));
                }
                return SetInput::Invalid(format!(
                    "'{}' is not a number — type the number of a card to mark or unmark it", quote_input(tok)));
            };
            if k >= n {
                return SetInput::Invalid(format!("{} is out of range — the cards are numbered 0-{}",
                    refused_number(tok, k), n.saturating_sub(1)));
            }
            ks.push(k);
        }
        SetInput::Toggle(ks)
    }

    /// The rows of the ordering screen, one per option, as `(index, lines)`
    /// — the lines unwrapped; the screen wraps them to its width. With the
    /// engine's per-trigger details a row says whose ability it is, its
    /// P/T, what it does and what set it off; without them (a prompt from
    /// an older save) it is the option's text.
    fn ordering_rows(view: &GameView, prompt: &OrderingPrompt) -> Vec<Vec<String>> {
        let _ = view;
        prompt.options.iter().enumerate().map(|(k, option)| {
            match prompt.details.get(k) {
                Some(d) => {
                    let pt = d.power_toughness.map(|(p, t)| format!(" {p}/{t}")).unwrap_or_default();
                    let what = if d.ability.is_empty() {
                        d.kind.clone()
                    } else {
                        format!("{}: {}", d.kind, d.ability)
                    };
                    vec![
                        format!("{} (#{}){pt} — {what}", d.source_name, d.source.0),
                        format!("triggered by: {}", d.cause),
                    ]
                }
                None => vec![option.clone()],
            }
        }).collect()
    }

    /// The oracle text of every distinct source among the triggers being
    /// ordered, from the registry — "all their info" includes what the card
    /// says, and a source that has already died is on no pane.
    fn ordering_sources(prompt: &OrderingPrompt) -> Vec<(String, Vec<String>)> {
        let registry = mtg_engine::cards::CardRegistry::with_all_cards();
        let mut seen: Vec<String> = Vec::new();
        let mut out = Vec::new();
        for d in prompt.details {
            if seen.contains(&d.source_name) { continue; }
            seen.push(d.source_name.clone());
            // By FACE name. `source_name` is the face the ability triggered
            // from (#996), and a card is named by its front face (CR 712.6a),
            // so a lookup by card name returned `None` for every transformed
            // DFC in the set and the `continue` below took the whole block
            // with it -- heading included, on a screen that said nothing
            // about the omission (#558).
            let Some(data) = registry.face_data_by_name(&d.source_name) else {
                // A source whose text cannot be found says so. The silence
                // was the worse half of the bug: a reader cannot tell a
                // screen whose sources have no text from one that chose not
                // to print any.
                out.push((d.source_name.clone(), vec!["  (no card text found for this source)".to_string()]));
                continue;
            };
            let cost = data.cost.as_ref().map(|c| format!(" {c}")).unwrap_or_default();
            let pt = match (data.power, data.toughness) {
                (Some(p), Some(t)) => format!(" {p}/{t}"),
                _ => String::new(),
            };
            let head = format!("{}{cost} — {}{pt}", data.name,
                mtg_engine::types::type_line(&data.supertypes, &data.card_types, &data.subtypes));
            let text: Vec<String> = data.oracle_text.lines().map(str::to_string).collect();
            out.push((head, text));
        }
        out
    }

    /// Paint the ordering screen and return the page of body lines it drew.
    fn draw_ordering_screen(view: &GameView, prompt: &OrderingPrompt, rows: &[Vec<String>],
                            notice: Option<&str>, offset: usize) -> BodyPage {
        let mut out = stdout();
        let (term_w, term_h) = terminal::size().unwrap_or((100, 30));
        let (w, h) = (term_w as usize, term_h as usize);
        let text_w = w.saturating_sub(2).max(20);
        clear_frame(&mut out);

        // Header: what is being decided.
        let rule = "The first you list goes on the stack FIRST and resolves LAST; the last you list resolves FIRST (CR 603.3b).";
        let mut header: Vec<(Style, String)> = vec![(Style::Title, " ORDER YOUR TRIGGERS".to_string())];
        for line in Self::word_wrap(prompt.description, text_w) {
            header.push((Style::Dim, format!(" {line}")));
        }
        header.push((Style::Plain, String::new()));

        // Body: the stack as it stands, the rows, and the sources.
        let idx_w = rows.len().saturating_sub(1).to_string().len();
        let indent = idx_w + 4;
        let mut body: Vec<(Style, String)> = Vec::new();
        body.push((Style::Bold, " Stack now (top first):".into()));
        if view.stack.is_empty() {
            body.push((Style::Dim, "   (empty)".into()));
        } else {
            for (i, item) in view.stack.iter().enumerate().take(6) {
                let line = format!("   {i}: {}", Self::stack_entry_headline(view, item));
                for l in Self::wrap_row(&line, text_w) { body.push((Style::Dim, l)); }
            }
            if view.stack.len() > 6 {
                body.push((Style::Dim, format!("   … and {} more (s = the whole stack)", view.stack.len() - 6)));
            }
        }
        body.push((Style::Plain, String::new()));
        body.push((Style::Bold, " Triggers to order:".into()));
        for (k, lines) in rows.iter().enumerate() {
            for (j, line) in lines.iter().enumerate() {
                let wrapped = Self::wrap_row(line, text_w.saturating_sub(indent).max(10));
                for (m, piece) in wrapped.into_iter().enumerate() {
                    if j == 0 && m == 0 {
                        body.push((Style::Row, format!("  {k:>idx_w$}: {piece}")));
                    } else {
                        let style = if j == 0 { Style::Plain } else { Style::Dim };
                        body.push((style, format!("{}{piece}", " ".repeat(indent))));
                    }
                }
            }
        }
        let sources = Self::ordering_sources(prompt);
        if !sources.is_empty() {
            body.push((Style::Plain, String::new()));
            body.push((Style::Bold, " Sources:".into()));
            // Oracle text is prose, so it breaks at spaces. `wrap_row`'s
            // comma-first rule is for the rows that are lists — it turned
            // "At the beginning of your upkeep, look at ..." into a stub
            // line with two words on it.
            for (head, text) in &sources {
                for l in Self::word_wrap(head, text_w.saturating_sub(2)) { body.push((Style::Plain, format!("  {l}"))); }
                for line in text {
                    for l in Self::word_wrap(line, text_w.saturating_sub(4)) { body.push((Style::Dim, format!("    {l}"))); }
                }
            }
        }

        // Footer: how to answer, the pane keys, any refusal, the input row.
        // Both footer rows are sentences, not lists: they break at spaces
        // and every continuation lines up under the first line's indent
        // rather than starting at column 0.
        let mut footer: Vec<(Style, String)> = Vec::new();
        for line in Self::wrap_indented(&format!(" {rule}"), text_w) { footer.push((Style::Dim, line)); }
        for line in Self::wrap_indented(ORDER_HOW_TO, text_w) { footer.push((Style::Dim, line)); }
        // The notice row and the input row are always reserved.
        let reserved = header.len() + footer.len() + 2;
        let avail = h.saturating_sub(reserved).max(1);
        let page = BodyPage::new(body.len(), avail, offset);

        let mut row: u16 = 0;
        let put = |out: &mut io::Stdout, row: &mut u16, style: Style, text: &str| {
            let _ = execute!(out, cursor::MoveTo(0, *row));
            // Every line here is placed, and counted, as one row: one wider
            // than the screen (the page marker, "… and N more") wrapped
            // under the next row's MoveTo and read garbled (#963's review).
            let text = &Self::clip_closed_or_cut(text, w.saturating_sub(1));
            match style {
                Style::Title => Self::print_colored(out, Color::Cyan, text),
                Style::Bold => { let _ = execute!(out, SetAttribute(Attribute::Bold), Print(text), SetAttribute(Attribute::Reset)); }
                Style::Dim => { let _ = execute!(out, SetAttribute(Attribute::Dim), Print(text), SetAttribute(Attribute::Reset)); }
                Style::Row => {
                    // "  N: " in bold, the rest through the mana colourer.
                    let split = text.find(": ").map_or(text.len(), |p| p + 2);
                    let _ = execute!(out, SetAttribute(Attribute::Bold), Print(&text[..split]), SetAttribute(Attribute::Reset));
                    Self::print_with_mana(out, &text[split..], None);
                }
                Style::Plain => Self::print_with_mana(out, text, None),
            }
            *row += 1;
        };
        for (s, l) in &header { put(&mut out, &mut row, *s, l); }
        for (s, l) in &body[page.start..page.end] { put(&mut out, &mut row, *s, l); }
        if page.paged {
            put(&mut out, &mut row, Style::Dim, &format!(
                " … showing lines {}-{} of {} — m/p = next/prev page", page.start + 1, page.end, body.len()));
        }
        for (s, l) in &footer { put(&mut out, &mut row, *s, l); }
        if let Some(msg) = notice {
            let _ = execute!(out, cursor::MoveTo(0, row), SetForegroundColor(Color::Red),
                Print(Self::notice_rows(&format!("  {msg}"), w, 1).concat()), ResetColor);
        }
        row += 1;
        let _ = execute!(out, cursor::MoveTo(0, row));
        let _ = out.flush();
        page
    }

    /// The card browser's key line. It names the way out of every state
    /// it can be in — Esc/Backspace were undiscoverable exactly when the
    /// list was empty (#124) — and the concede word, which this browser
    /// takes through its filter rather than a line reader (#715).
    fn card_browser_footer(filter: &str, can_decline: bool, nothing_shown: bool) -> &'static str {
        if is_concede_word(filter) {
            return "Enter = concede the game (asks to confirm)  |  Esc or Backspace clears the filter";
        }
        match (can_decline, nothing_shown && !filter.is_empty()) {
            (_, true) => "no matches  |  Esc or Backspace clears the filter  |  type concede + Enter to concede",
            (true, false) =>
                "↑↓ navigate  |  type to filter  |  Enter to select  |  Esc (empty filter) = take nothing  |  concede",
            (false, false) =>
                "↑↓ navigate  |  type to filter  |  Enter to select  |  Esc = clear filter  |  concede",
        }
    }

    fn library_search_ui(view: &GameView, actions: &[Action], title: &str, decline: Option<Action>) -> Action {
        begin_decision(view.you, "library-search");

        use mtg_engine::actions::ResolvedChoice;

        // Collect card info for each option.
        struct CardInfo {
            name: String,
            type_line: String,
            oracle_text: String,
            cost: String,
            pt: String,
            action_index: usize,
        }
        let mut cards: Vec<CardInfo> = Vec::new();
        // Naming a card (Nevermore) offers every non-land name in the
        // registry — 253 of them — as `ChosenIndex`, which this browser used
        // to ignore, so the one prompt in the game with hundreds of
        // homogeneous options was the one prompt that fell through to a flat
        // forward-only paged list. Finding Geistflame in it meant paging past
        // it and then eleven more presses to wrap around (issue #255).
        let by_name = mtg_engine::cards::CardRegistry::with_all_cards();
        for (i, action) in actions.iter().enumerate() {
            if let Action::ResolveChoice { choice: ResolvedChoice::ChosenIndex(_, name) } = action {
                let (type_line, oracle_text, cost, pt) = by_name.get_id_by_name(name)
                    .and_then(|cid| by_name.card_data(cid))
                    .map(|d| {
                        let types: Vec<&str> = d.card_types.iter().map(|t| match t {
                            CardType::Creature => "Creature",
                            CardType::Instant => "Instant",
                            CardType::Sorcery => "Sorcery",
                            CardType::Enchantment => "Enchantment",
                            CardType::Artifact => "Artifact",
                            CardType::Land => "Land",
                            CardType::Planeswalker => "Planeswalker",
                        }).collect();
                        let pt_str = match (d.power, d.toughness) {
                            (Some(pw), Some(t)) => format!("{pw}/{t}"),
                            _ => String::new(),
                        };
                        (types.join(" "), d.oracle_text.clone(),
                         d.cost.as_ref().map(|mc| format!("{mc}")).unwrap_or_default(), pt_str)
                    })
                    .unwrap_or_default();
                cards.push(CardInfo {
                    name: name.clone(), type_line, oracle_text, cost, pt, action_index: i,
                });
                continue;
            }
            if let Action::ResolveChoice { choice: ResolvedChoice::ChosenCard(id) } = action {
                let name = Self::perm_name(view, *id);
                // Look up card info from library cards or hand.
                let (type_line, oracle_text, cost, pt) = view.your_library_cards.iter()
                    .find(|c| c.object_id == *id)
                    .or_else(|| view.your_hand.iter().find(|c| c.object_id == *id))
                    .map(|c| {
                        let types: Vec<&str> = c.card_types.iter().map(|t| match t {
                            CardType::Creature => "Creature",
                            CardType::Instant => "Instant",
                            CardType::Sorcery => "Sorcery",
                            CardType::Enchantment => "Enchantment",
                            CardType::Artifact => "Artifact",
                            CardType::Land => "Land",
                            CardType::Planeswalker => "Planeswalker",
                        }).collect();
                        let type_str = types.join(" ");
                        let cost_str = c.cost.as_ref().map(|mc| format!("{mc}")).unwrap_or_default();
                        let pt_str = match (c.power, c.toughness) {
                            (Some(p), Some(t)) => format!("{p}/{t}"),
                            _ => String::new(),
                        };
                        (type_str, c.oracle_text.clone(), cost_str, pt_str)
                    })
                    .unwrap_or_default();
                cards.push(CardInfo { name, type_line, oracle_text, cost, pt, action_index: i });
            }
        }

        let mut filter = String::new();
        let mut selected: usize = 0;
        let mut out = stdout();

        tui_raw_on();
        // A paste in the filter box must arrive as one Paste event, never as
        // keystrokes whose embedded newline SELECTS a card and whose next
        // line answers the following prompt (issue #106; same hardening as
        // read_line, #50).
        let _ = execute!(out, event::EnableBracketedPaste);

        loop {
            // Filter cards by name.
            let filtered: Vec<&CardInfo> = if filter.is_empty() {
                cards.iter().collect()
            } else {
                let lower = filter.to_lowercase();
                cards.iter().filter(|c| c.name.to_lowercase().contains(&lower)).collect()
            };

            // Clamp selection.
            if selected >= filtered.len() && !filtered.is_empty() {
                selected = filtered.len() - 1;
            }

            // Render.
            clear_frame(&mut out);
            // The header names the effect and the choice ("Forbidden
            // Alchemy: choose a card to put into your hand") — the literal
            // "Search Library" implied free tutoring for prompts that
            // reveal a fixed set, or discard from hand (issue #95).
            // Every row of this screen is measured in the rows it renders to,
            // and the list gets what is left (#783). The list was sized as
            // the terminal less a guessed eight, while the detail and the
            // footer took ten or more, so any list longer than that — every
            // unfiltered Nevermore — scrolled the title, the Filter line and
            // the highlighted row off the top. Nothing printed is wider than
            // the terminal, so nothing is wrapped by it.
            let (term_w_now, term_height) = terminal::size().unwrap_or((80, 24));
            let width = (term_w_now as usize).saturating_sub(1).max(10);
            let _ = execute!(out, SetForegroundColor(Color::Yellow),
                Print(clip_cols(&format!("═══ {title} ═══"), width)), Print("\n\r"),
                ResetColor);
            // Clipped by display columns; an unclipped 10k-char filter was
            // 50 rows of echo re-painted per keystroke and looked like a
            // hang (#109). The tail is shown — it's what was last typed.
            let avail = (term_w_now as usize).saturating_sub("Filter: _".len() + 1);
            let shown = if str_cols(&filter) > avail {
                let tail: String = filter.chars().rev().collect::<String>();
                let mut kept = clip_cols(&tail, avail.saturating_sub(1));
                kept = kept.chars().rev().collect();
                format!("\u{2026}{kept}")
            } else {
                filter.clone()
            };
            let _ = execute!(out, Print(format!("Filter: {shown}_\n\r\n\r")));

            // The rows under the list, laid out before it is sized.
            let no_match = filtered.is_empty() && !filter.is_empty();
            let detail: Vec<String> = filtered.get(selected).map(|card| {
                let mut lines = vec![String::new()];
                lines.push(Self::clip_closed_or_cut(&format!("  {} {}", card.name, card.cost), width));
                let pt = if card.pt.is_empty() { String::new() } else { format!("  {}", card.pt) };
                lines.push(clip_cols(&format!("  {}{pt}", card.type_line), width));
                lines.extend(Self::oracle_lines(&card.oracle_text, width + 1));
                lines
            }).unwrap_or_default();
            let footer = Self::wrap_indented(
                &Self::card_browser_footer(&filter, decline.is_some(), filtered.is_empty()), width);
            let max_list = (term_height as usize)
                .saturating_sub(3 + usize::from(no_match) + detail.len() + 1 + footer.len())
                .max(1);

            let start = selected.saturating_sub(max_list / 2);
            let visible: Vec<_> = filtered.iter().enumerate().skip(start).take(max_list).collect();

            // An empty result on a mandatory prompt must say so — a blank
            // list with "Enter to select" read as a hung game (issue #124).
            if no_match {
                let _ = execute!(out, SetForegroundColor(Color::Yellow),
                    Print(clip_cols(&format!("  No cards match '{shown}' — press Esc or Backspace to clear the filter."), width)),
                    Print("\n\r"), ResetColor);
            }

            for (i, card) in &visible {
                if *i == selected {
                    let _ = execute!(out, SetForegroundColor(Color::Black),
                        SetAttribute(Attribute::Reverse),
                        Print(clip_cols(&format!(" > {} ", card.name), width)),
                        SetAttribute(Attribute::Reset),
                        ResetColor,
                        Print("\n\r"));
                } else {
                    let _ = execute!(out, Print(clip_cols(&format!("   {}", card.name), width)), Print("\n\r"));
                }
            }

            // Show detail for selected card: the name and cost, the type
            // line, then the oracle text, wrapped under its indent like the
            // detail pages' (#777).
            for (k, line) in detail.iter().enumerate() {
                match k {
                    0 => {}
                    1 => Self::print_with_mana(&mut out, line, Some(Color::Cyan)),
                    2 => { let _ = execute!(out, SetForegroundColor(Color::DarkGrey), Print(line), ResetColor); }
                    _ => { let _ = execute!(out, Print(line)); }
                }
                let _ = execute!(out, ResetColor, Print("\n\r"));
            }

            // The footer, with no newline after its last row: one more
            // would scroll the screen by a row.
            let _ = execute!(out, Print("\n\r"), SetForegroundColor(Color::DarkGrey),
                Print(footer.join("\n\r")), ResetColor);
            let _ = out.flush();

            // Read input.
            let Some(ev) = read_event_guarded() else { continue };
            // Only the paste's first line reaches the filter; its newlines
            // never act as Enter (issue #106).
            if let Event::Paste(pasted) = &ev {
                let first = pasted.split(['\r', '\n']).next().unwrap_or("");
                filter.push_str(first);
                selected = 0;
                continue;
            }
            if let Event::Key(KeyEvent { code, modifiers, .. }) = ev {
                match code {
                    // The browser reads keys, not lines, so the word every
                    // other prompt takes (#676) arrives here as a filter:
                    // Enter on exactly that filter concedes, confirmed, and
                    // a "no" leaves the browser as it was, filter cleared
                    // (#715).
                    KeyCode::Enter if is_concede_word(&filter) => {
                        let _ = execute!(out, event::DisableBracketedPaste);
                        Self::concede_if_confirmed(None);
                        tui_raw_on();
                        let _ = execute!(out, event::EnableBracketedPaste);
                        filter.clear();
                        selected = 0;
                    }
                    KeyCode::Enter => {
                        if let Some(card) = filtered.get(selected) {
                            let _ = execute!(out, event::DisableBracketedPaste);
                            tui_raw_off();
                            clear_frame(&mut out);
                            return actions[card.action_index].clone();
                        }
                    }
                    KeyCode::Up => {
                        selected = selected.saturating_sub(1);
                    }
                    KeyCode::Down => {
                        if selected + 1 < filtered.len() { selected += 1; }
                    }
                    KeyCode::Backspace => {
                        filter.pop();
                        selected = 0;
                    }
                    KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                        let _ = execute!(out, event::DisableBracketedPaste);
                        quit_at_prompt();
                    }
                    KeyCode::Char(c) if !modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                        filter.push(c);
                        selected = 0;
                    }
                    KeyCode::Esc => {
                        // With an empty filter, Esc declines an optional
                        // search ("you may search...", CR 701.23b) — the
                        // decline entry that used to force this prompt into
                        // a flat menu (issue #111). With text in the filter
                        // it clears the filter first, as before.
                        if filter.is_empty() {
                            if let Some(decline_action) = decline {
                                let _ = execute!(out, event::DisableBracketedPaste);
                                tui_raw_off();
                                clear_frame(&mut out);
                                return decline_action;
                            }
                        }
                        filter.clear();
                        selected = 0;
                    }
                    _ => {}
                }
            }
        }
    }

    /// Every object an action names, in a fixed order — what makes one
    /// offered action a different offer from another.
    ///
    /// The disambiguating `(#id)` used to be added by a block that matched
    /// ONE action variant, `ResolveChoice::ChosenTarget(Some(Object))`, so
    /// every other kind of row that can collide fell out of it silently: two
    /// Wooden Stakes offering the same ability, two identical duals offering
    /// the same mana, two Islands to play (issue #257).
    fn action_object_ids(action: &Action) -> Vec<u64> {
        use mtg_engine::actions::ResolvedChoice;
        fn of_targets(targets: &[Target], ids: &mut Vec<u64>) {
            ids.extend(targets.iter().filter_map(|t| match t {
                Target::Object(id) => Some(id.0),
                _ => None,
            }));
        }
        let mut ids = Vec::new();
        match action {
            Action::PlayLand { object_id } => ids.push(object_id.0),
            // Two untapped Islands making {U} are the same offer: which one
            // taps changes nothing a player can act on, and numbering every
            // land in a six-land board would be noise, not information.
            Action::ActivateManaAbility { .. } => {}
            Action::CastSpell { object_id, targets, sacrifice, .. } => {
                ids.push(object_id.0);
                of_targets(targets, &mut ids);
                if let Some(sac) = sacrifice { ids.push(sac.0); }
            }
            Action::ActivateAbility { object_id, targets, sacrifice, .. } => {
                ids.push(object_id.0);
                of_targets(targets, &mut ids);
                if let Some(sac) = sacrifice { ids.push(sac.0); }
            }
            Action::ActivateLoyaltyAbility { object_id, targets, .. } => {
                ids.push(object_id.0);
                of_targets(targets, &mut ids);
            }
            Action::DiscardCards { cards } | Action::BottomCards { cards } =>
                ids.extend(cards.iter().map(|c| c.0)),
            Action::DeclareBlockers { assignments } =>
                ids.extend(assignments.iter().flat_map(|(b, a)| [b.0, a.0])),
            Action::DeclareAttackers { attackers, planeswalker_attacks } => {
                ids.extend(attackers.iter().map(|(a, _)| a.0));
                ids.extend(planeswalker_attacks.iter().flat_map(|(a, pw)| [a.0, pw.0]));
            }
            Action::ResolveChoice { choice } => match choice {
                ResolvedChoice::ChosenTarget(Some(t)) => of_targets(std::slice::from_ref(t), &mut ids),
                ResolvedChoice::ChosenCard(id) => ids.push(id.0),
                ResolvedChoice::ChosenSubset(objs) | ResolvedChoice::ChosenExileSet(objs)
                | ResolvedChoice::ChosenObjectSet(objs) =>
                    ids.extend(objs.iter().map(|o| o.0)),
                // Nothing this row names is an object: an index, a yes/no, a
                // funding plan. Two such rows that read alike ARE the same
                // offer, and adding a number to them would say nothing.
                _ => {}
            },
            Action::PassPriority | Action::Concede | Action::PlayerConcedes { .. } | Action::AbandonGame | Action::Forfeit
            | Action::MulliganKeep | Action::MulliganMull => {}
        }
        ids
    }

    /// The menu row for an action with no arm of its own, carrying the
    /// objects it names so two rows that read alike can still be told apart.
    fn menu_label_for(view: &GameView, action: &Action) -> MenuLabel {
        MenuLabel {
            text: Self::format_action(view, action),
            ids: Self::action_object_ids(action),
            anchors: Vec::new(),
        }
    }


    /// Build the priority menu: the rows, and what each row stands for.
    ///
    /// Pure — no terminal, no input — so "every row names a different action"
    /// is a testable contract. It was inline in `choose_action` above a
    /// blocking read, which is how a menu that renders two different equips
    /// as one line kept shipping (issues #257, #258). Crate-visible so
    /// `surface_parity.rs` can hold its rows against the LLM seat's.
    pub(crate) fn build_action_menu(view: &GameView, legal: &mtg_engine::engine::LegalActions)
        -> (Vec<DisplayEntry>, Vec<MenuLabel>)
    {
        let legal_actions = &legal.actions;
        // Build a collapsed display list: non-CastSpell actions + one entry per castable spell.
        // Each entry maps to either a direct action or an interactive casting flow.
        let mut display: Vec<DisplayEntry> = Vec::new();
        let mut display_labels: Vec<MenuLabel> = Vec::new();
        // Keyed by (object, the cost it pays): a spell that can be cast both
        // normally and via Rooftop Storm's "without paying its mana cost" is
        // TWO menu rows — collapsing on the object alone dropped the
        // CR 601.2b choice (issue #128).
        //
        // Keyed by what the cost *is*, not by whether there is one. CR
        // 113.2c lets one graveyard card carry several flashback instances
        // at once — a granted one from Past in Flames alongside its printed
        // one — and the engine offers each as its own way to cast. The bool
        // could not tell them apart, so the second flashback cost was
        // dropped from the menu and could not be chosen at all, while the
        // LLM seat was offered both (issue #610). The key is the engine's
        // own, shared with the LLM seat (`crate::cast_offer_key`).
        let mut seen_spell_objects: Vec<crate::CastOfferKey> = Vec::new();
        // Keyed the way an ability is identified: the permanent, which of its
        // abilities, and — for an ability an Aura granted — whose ability it
        // is (`crate::ability_offer_key`). Two abilities on one permanent
        // stay two rows (#61), and two copies of one equipment stay two rows
        // (#257).
        let mut seen_abilities: Vec<crate::AbilityOfferKey> = Vec::new();

        // Ordering: non-tap actions, cast spells, tap actions, concede last.
        let mut deferred_taps: Vec<(usize, MenuLabel)> = Vec::new();
        let mut deferred_concede: Option<(usize, MenuLabel)> = None;
        let mut seen_cast_labels: Vec<String> = Vec::new();
        for (i, action) in legal_actions.iter().enumerate() {
            match action {
                Action::CastSpell { object_id, alternative_cost, .. } => {
                    // Skip expanded CastSpell entries — use castable_spells instead.
                    let key = crate::cast_offer_key(*object_id, alternative_cost.as_ref());
                    if !seen_spell_objects.contains(&key) {
                        // Find the CastableSpell entry for this way to cast.
                        if let Some(cs_idx) = legal.castable_spells.iter()
                            .position(|cs| crate::cast_offer_key(cs.object_id, cs.alternative_cost.as_ref()) == key)
                        {
                            seen_spell_objects.push(key);
                            let cs = &legal.castable_spells[cs_idx];
                            let label = Self::cast_row_label(view, cs);
                            // Deduplicate identical cast labels (e.g. two copies of same spell).
                            let full = label.full();
                            if seen_cast_labels.contains(&full) { continue; }
                            seen_cast_labels.push(full);
                            display.push(DisplayEntry::Cast(cs_idx));
                            display_labels.push(label);
                        }
                    }
                }
                Action::ActivateManaAbility { .. } => {
                    // Defer tap actions to appear after cast spells.
                    deferred_taps.push((i, Self::menu_label_for(view, action)));
                }
                Action::Concede => {
                    // Defer concede to always be last.
                    deferred_concede = Some((i, MenuLabel::plain(Self::format_action(view, action))));
                }
                // The ability's own text goes in the label: without it two
                // different abilities on one permanent rendered identically
                // and the player could not tell a 2-mana ability from a
                // 5-mana one (#61). The engine already collapses the metadata
                // into activatable_abilities, description included.
                Action::ActivateAbility { object_id, ability_index, source_card_id, .. } => {
                    // One row per ABILITY, not per way of filling its slots.
                    //
                    // The engine enumerates one `ActivateAbility` per
                    // (target, sacrifice) pair, so an ability that both
                    // targets and has a chooseable sacrifice cost takes
                    // `|targets| x |sacrifices|` rows: 25 at five creatures,
                    // 171 for Skirsdag Cultist at eight a side, 6400 at forty
                    // (#471). No question may grow faster than the board —
                    // that menu is unreadable, and it pushed "Play land" from
                    // row 1 to row 26 and three pages down.
                    //
                    // The slots are asked one at a time instead, off
                    // `activatable_abilities`: the engine already publishes
                    // that collapsed view with `option_combos` on it, and the
                    // LLM seat has always answered through it.
                    let key = crate::ability_offer_key(*object_id, *ability_index, *source_card_id);
                    if seen_abilities.contains(&key) { continue; }
                    let found = legal.activatable_abilities.iter().position(|ab|
                        crate::ability_offer_key(ab.object_id, ab.ability_index, ab.source_card_id) == key);
                    seen_abilities.push(key);
                    match found {
                        Some(ab_idx) => {
                            display.push(DisplayEntry::Ability(ab_idx));
                            display_labels.push(
                                Self::ability_row_label(view, &legal.activatable_abilities[ab_idx]));
                        }
                        // No collapsed entry to ask from. The enumerated
                        // action still goes on the menu: an ability with no
                        // row is an ability the player cannot use at all.
                        None => {
                            display.push(DisplayEntry::Direct(i));
                            display_labels.push(MenuLabel::plain(Self::format_action(view, action)));
                        }
                    }
                }
                // Choose-cards-from-hand menus: two Forests are
                // interchangeable, so options whose labels render identically
                // are one choice, not several. Ten of a 35-entry bottoming
                // menu were unreadable duplicates (#54). Only these variants:
                // elsewhere an identical label can hide a genuinely different
                // action (two abilities on one permanent — #61).
                Action::BottomCards { .. } | Action::DiscardCards { .. } => {
                    let label = Self::format_action(view, action);
                    if display_labels.iter().any(|l: &MenuLabel| l.full() == label) { continue; }
                    display.push(DisplayEntry::Direct(i));
                    display_labels.push(MenuLabel::plain(label));
                }
                _ => {
                    display.push(DisplayEntry::Direct(i));
                    display_labels.push(Self::menu_label_for(view, action));
                }
            }
        }

        // Append deferred tap actions after cast spells.
        for (action_idx, label) in deferred_taps {
            display.push(DisplayEntry::Direct(action_idx));
            display_labels.push(label);
        }

        // Concede is always last.
        if let Some((action_idx, label)) = deferred_concede {
            display.push(DisplayEntry::Direct(action_idx));
            display_labels.push(label);
        }

        (display, display_labels)
    }

}

impl Player for CliPlayer {
    fn name(&self) -> &str {
        &self.name
    }

    fn choose_action(&mut self, view: &GameView, legal: &mtg_engine::engine::LegalActions) -> Action {
        // `concede` is accepted at every screen (#676), not only as the
        // priority menu's last row.
        answer_or_concede(|| self.choose_action_screen(view, legal))
    }
}

impl CliPlayer {
    fn choose_action_screen(&mut self, view: &GameView, legal: &mtg_engine::engine::LegalActions) -> Action {
        let legal_actions = &legal.actions;
        self.end_pass_mode_unless_priority(legal);

        // X-cost funding: prompt the user for an X value and auto-distribute
        // across pool mana and tap sources (pool first, then by category).
        // A richer per-source UI could be added later.
        if let Some(mtg_engine::state::ResolutionChoiceKind::ChooseXFunding {
            options, description, is_ability, ..
        }) = legal.resolution_prompt.as_ref()
        {
            // Nothing is spent at either funding prompt now: an X-cost
            // ability announces X before it pays, the way a spell does
            // (CR 601.2b before 601.2h via 602.2b, issue #290), so both are
            // cancellable (#123).
            return Self::prompt_x_funding(view, options, description, *is_ability);
        }

        // Exile-from-graveyard: prompt for a space-separated list of indices.
        if let Some(mtg_engine::state::ResolutionChoiceKind::ChooseExileFromGraveyard {
            options, min, max, description, ..
        }) = legal.resolution_prompt.as_ref()
        {
            return Self::prompt_exile_from_graveyard(view, options, *min, *max, description);
        }

        // A set of objects chosen while an effect resolves: the same
        // marking screen. Curse of Oblivion used to ask "choose a card",
        // then "choose another".
        if let Some(mtg_engine::state::ResolutionChoiceKind::ChooseObjectSet {
            options, min, max, description, effect,
        }) = legal.resolution_prompt.as_ref()
        {
            let cost = matches!(effect, mtg_engine::state::PendingEffect::PayActivationTaps { .. });
            return Self::prompt_object_set(view, options, *min, *max, description, cost);
        }

        // An "up to N" target slot: the same marking screen. The engine
        // stopped enumerating one cast per subset (issue #360), so this is
        // where the targets are chosen.
        if let Some(mtg_engine::state::ResolutionChoiceKind::ChooseTargetSet {
            options, min, max, description, fixed, ..
        }) = legal.resolution_prompt.as_ref()
        {
            return Self::prompt_target_set(view, options, fixed, *min, *max, description);
        }

        // A set of cards out of a list: a checklist, not a menu of every
        // way of choosing (issue #360). Toggling is the whole interaction.
        if let Some(prompt) = legal.set_prompt.as_ref() {
            return Self::prompt_card_set(view, prompt, legal.context.as_deref().unwrap_or("CHOOSE CARDS"));
        }

        // Pile division: prompt for the indices that form pile 1.
        if let Some(mtg_engine::state::ResolutionChoiceKind::DividePermanentsIntoPiles {
            permanents, description, ..
        }) = legal.resolution_prompt.as_ref()
        {
            return Self::prompt_pile_division(view, permanents, description);
        }

        // An ordering is one decision, answered on one screen that shows
        // everything being ordered (issue #325): the triggers a player puts
        // on the stack (CR 603.3b). The prompt is a flat `ChosenIndex` list
        // too, and past eight options the card browser below used to take
        // it — the whole board, the stack and every pane shortcut gone at
        // the one decision where the stack is what the player needs.
        if let Some(mtg_engine::state::ResolutionChoiceKind::ChooseTriggerOrder {
            description, options, details, ..
        }) = legal.resolution_prompt.as_ref()
        {
            return Self::prompt_ordering(view, &OrderingPrompt { description, options, details });
        }

        // How much of an attacker's damage goes to one blocker (CR
        // 510.1c, #637): one number, read on one line, not a menu row
        // per amount.
        if let Some(mtg_engine::state::ResolutionChoiceKind::AssignCombatDamage {
            description, min, max, lethal, options, ..
        }) = legal.resolution_prompt.as_ref()
        {
            return Self::prompt_damage_amount(view, description, *min, *max, *lethal, options);
        }

        // Special case: library search — show interactive card browser.
        if Self::uses_card_browser(legal) {
            // An OPTIONAL search (CR 701.23b: "you may search...") carries
            // one trailing ChosenTarget(None) decline, which the browser
            // takes along and offers on Esc (issue #111).
            let decline = legal_actions.iter().find(|a| matches!(a,
                Action::ResolveChoice { choice: mtg_engine::actions::ResolvedChoice::ChosenTarget(None) }
            )).cloned();
            let title = legal.context.as_deref().unwrap_or("Choose a card");
            return Self::library_search_ui(view, legal_actions, title, decline);
        }

        let has_pass = legal_actions.iter().any(|a| matches!(a, Action::PassPriority));

        // Auto-pass when the only options are Pass and Concede.
        // (The engine handles the smarter mana-ability check with potential mana.)
        let only_pass_concede = legal_actions.iter().all(|a| matches!(a,
            Action::PassPriority | Action::Concede
        ));
        // Pass mode's stops are not asked here: the engine shows a pass-only
        // menu only when something observes every submit, and passes it
        // otherwise. A target Main Phase 1 that goes by this way ends it at
        // the next menu (`BreakReason::TargetMainPassed`, #972).
        if only_pass_concede && has_pass {
            return Action::PassPriority;
        }

        // Pass mode: auto-pass until a break condition is met.
        if let Some(ref mode) = self.pass_mode.clone() {
            if has_pass {
                if Self::should_break_pass(view, legal, mode).is_some() {
                    self.pass_mode = None;
                } else {
                    return Action::PassPriority;
                }
            }
        }

        let (display, display_labels) = Self::build_action_menu(view, legal);

        // Issue #71: a decision of a different identity (seat or prompt
        // kind) must not consume keystrokes typed against an earlier
        // prompt. Every menu with a Pass option is the one ordinary
        // priority menu — a single kind, whatever the step, so holding
        // Enter to pass through your own turn keeps working. A menu
        // without Pass is a mandatory choice (discard, sacrifice,
        // bottoming, search), keyed by its context string.
        let kind = if has_pass { "priority" } else { legal.context.as_deref().unwrap_or("") };
        begin_decision(view.you, kind);

        let mut notice: Option<String> = self.pending_autopass.take()
            .and_then(|n| Self::auto_pass_notice(n, self.pass_mode.is_some()));
        let mut menu_offset = 0usize;
        loop {
            let pass_label = self.pass_mode.as_ref().map(|m| match m {
                PassMode::UntilNextTurn { .. } => "AUTO-PASS",
            });
            // The notice goes UNDER the heading, not in place of it: the
            // question a mandatory prompt is asking has to stay on the
            // screen while the player is being told their last keystroke
            // was refused.
            let page = Self::render_paged_noticed(view, Some(&display_labels),
                legal.context.as_deref(), notice.take().as_deref(),
                &view.display_log, &self.card_filter, pass_label, menu_offset, 0);


            // Read input
            let (term_w, _) = terminal::size().unwrap_or((100, 30));
            let side = term_w as usize / 5;
            let col = u16::try_from(side + 1).unwrap_or(u16::MAX);
            // The menu is repainted on resize, so the frame is never left
            // at the old width for the player to type blindly into (#250).
            let filter = self.card_filter.clone();
            let context = legal.context.clone();
            // The page a resize redraws is the page m/p turn: the menu paged
            // by the page measured before the resize, so the first m after
            // a shrink did nothing or skipped rows (#780).
            let page = std::cell::RefCell::new(page);
            let input = Self::read_line_with_search_redrawing(col, &|| {
                *page.borrow_mut() = Self::render_paged(view, Some(&display_labels), context.as_deref(),
                    &view.display_log, &filter, pass_label, menu_offset);
            });
            let page = page.take();

            // '/' triggers card search immediately (returns None to re-render)
            if input.is_none() {
                notice = Self::run_card_search(view, &display_labels, context.as_deref(), menu_offset);
                continue;
            }
            let input = input.unwrap();

            // Keyboard shortcuts
            match input.as_str() {
                "g" => {
                    Self::show_graveyards(view);
                    continue;
                }
                "e" => {
                    Self::show_exile(view);
                    continue;
                }
                "i" => {
                    Self::show_battlefield_inspector(view);
                    continue;
                }
                "s" => {
                    Self::show_stack(view);
                    continue;
                }
                "f" => {
                    // The switch, both ways. Auto-pass could be turned on and
                    // never off: nothing cleared `pass_mode` but a break, no
                    // key toggled it, and at the one kind of screen that ever
                    // SHOWS `[AUTO-PASS]` — a mandatory menu, with no Pass —
                    // this arm was wrapped in `if has_pass` and swallowed the
                    // key without a word (issue #296). Since #799 a menu
                    // with no Pass ends auto-pass before it is drawn, so no
                    // screen shows `[AUTO-PASS]` and this arm finds it off;
                    // it stays as the off switch should a menu ever be drawn
                    // with the mode on.
                    if self.pass_mode.is_some() {
                        self.pass_mode = None;
                        notice = Some("Auto-pass off.".to_string());
                        continue;
                    }
                    if !has_pass {
                        notice = Some(
                            "Auto-pass passes priority, and this prompt is a mandatory choice \
                             — answer it with an option number.".to_string());
                        continue;
                    }
                    // Pass until my next Main Phase 1 (F6-like). The break
                    // check runs against the CURRENT prompt first: if it
                    // would already break here, engaging would pass over the
                    // decision it exists to stop for (issue #48).
                    match Self::try_engage_auto_pass(view, legal) {
                        Ok(mode) => {
                            // Pressing 'f' at your own main phase is a
                            // deliberate skip of the rest of the turn — but it
                            // used to be a silent one, and the same menu one
                            // step later refused with a message that named the
                            // spell it had just declined (issue #294). Say
                            // what it declined, on the next screen shown.
                            self.pass_mode = Some(mode);
                            self.pending_autopass = Some(Self::declined_by_auto_pass(&legal.actions));
                            return Action::PassPriority;
                        }
                        Err(reason) => {
                            notice = Some(format!(
                                "Auto-pass not engaged: this prompt has {}.", reason.describe()));
                        }
                    }
                    continue;
                }
                // Only the chord's own answer: the line reader hands back
                // what was typed, so a person who typed this word ended the
                // game with no rebuild ever asked for (#1051's review).
                "__hot_reload__" if HOT_RELOAD_REQUESTED.load(std::sync::atomic::Ordering::SeqCst) => {
                    // Hot reload triggered by rapid 'rr' in raw mode. This is
                    // the PROCESS stopping, not a seat quitting: it used to be
                    // spelled `Concede`, which the engine recorded, so asking
                    // for a rebuild wrote "p0 conceded" permanently into the
                    // run's --log followed by a fresh GAME_START and a replay
                    // of the same game (issue #233).
                    return Action::AbandonGame;
                }
                "l" => {
                    Self::show_log(&view.display_log);
                    continue;
                }
                // Page a menu longer than the pane (issue #96); wraps back
                // to the top after the last page. A no-op on a menu that
                // fits, so 'm' never falls through to be misread as input.
                "m" => {
                    menu_offset = Self::next_menu_offset(
                        menu_offset, page.shown, display_labels.len());
                    continue;
                }
                // Backwards, because paging was forward-only: overshooting a
                // long list meant going all the way around (issue #255).
                "p" => {
                    menu_offset = Self::prev_menu_offset_lines(
                        &page.heights, page.avail, menu_offset, page.marker_h);
                    continue;
                }

                "" => {
                    // Enter = pass if available. Without a Pass option this
                    // is a mandatory choice with no "do nothing" — refuse
                    // bare Enter out loud instead of silently re-rendering:
                    // 30 swallowed Enters at a cleanup discard read as a
                    // hung game (issue #76, the menu sibling of #42).
                    if has_pass {
                        return Action::PassPriority;
                    }
                    notice = Some(format!("{} — mandatory: enter an option number",
                        legal.context.as_deref().unwrap_or("This choice")));
                    continue;
                }
                _ => {}
            }

            // Deck browser
            if input == "d" {
                Self::show_deck_browser(view);
                continue;
            }

            // (Card search is handled before this point via read_line_with_search)

            if let Ok(idx) = input.parse::<usize>() {
                if idx < display.len() {
                    match &display[idx] {
                        DisplayEntry::Direct(action_idx) => {
                            let action = &legal_actions[*action_idx];
                            if matches!(action, Action::Concede) {
                                // The menu as its reader redraws it, without
                                // the last refusal: the question is not about
                                // that input (#1019's review — the row, as
                                // the typed word already was).
                                Self::render_paged(view, Some(&display_labels), legal.context.as_deref(),
                                    &view.display_log, &self.card_filter, pass_label, menu_offset);
                                let _ = execute!(stdout(), cursor::MoveTo(col, cursor::position().unwrap_or((0, 24)).1));
                                if !Self::confirm_yn("  Are you sure you want to concede? (y/n)> ", Some(&|| {
                                    Self::render_paged(view, Some(&display_labels), legal.context.as_deref(),
                                        &view.display_log, &self.card_filter, pass_label, menu_offset);
                                })) {
                                    continue;
                                }
                            }
                            return action.clone();
                        }
                        DisplayEntry::Cast(cs_idx) => {
                            let cs = &legal.castable_spells[*cs_idx];
                            if let Some(action) = Self::choose_targets(view, cs) {
                                return action;
                            }
                            // User cancelled target selection — re-render
                        }
                        DisplayEntry::Ability(ab_idx) => {
                            let ab = &legal.activatable_abilities[*ab_idx];
                            if let Some(action) = Self::choose_ability_options(view, ab) {
                                return action;
                            }
                            // Cancelled at a slot — re-render, nothing spent.
                        }
                    }
                    continue;
                }
            }
            // Invalid input: say so (issue #76 — a silent re-render at a
            // full-screen menu is indistinguishable from a hung game).
            notice = Some(format!("Invalid input '{}' — enter a number 0-{}",
                quote_input(&input), display.len().saturating_sub(1)));
        }
    }

}

impl CliPlayer {
    /// Show the game state with a spinning indicator on the opponent's
    /// caret while the AI thinks. Drop the returned handle to stop.
    #[must_use]
    pub fn start_thinking(view: &GameView) -> SpinnerHandle {
        Self::render(view, None, &view.display_log, "", None);

        let (term_w, _) = terminal::size().unwrap_or((100, 30));
        let side = term_w as usize / 5;
        let col = u16::try_from(side + 1).unwrap_or(u16::MAX);
        // Opponent stats are always at row 2 from the human's perspective
        // (row 0 = turn bar, row 1 = BATTLEFIELD label, row 2 = opp stats)
        let spinner_row: u16 = 2;

        let running = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let running_clone = running.clone();

        let handle = std::thread::spawn(move || {
            let frames = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
            let mut i = 0;
            let mut out = stdout();
            while running_clone.load(std::sync::atomic::Ordering::SeqCst) {
                {
                    // Painted under the lock `stop_working` waits on, and
                    // only while still running once it is held.
                    let _paint = match WORKING_PAINT.lock() { Ok(g) => g, Err(e) => e.into_inner() };
                    if !running_clone.load(std::sync::atomic::Ordering::SeqCst) {
                        break;
                    }
                    let _ = execute!(out,
                        cursor::SavePosition,
                        cursor::MoveTo(col, spinner_row),
                        SetForegroundColor(Color::Red),
                        Print(frames[i % frames.len()]),
                        ResetColor,
                        cursor::RestorePosition,
                    );
                    let _ = out.flush();
                }
                std::thread::sleep(std::time::Duration::from_millis(80));
                i += 1;
            }
            // Don't restore caret — the next render overwrites it.
        });

        let _ = handle; // detach — it stops when `running` goes false
        *match THINKING.lock() { Ok(g) => g, Err(e) => e.into_inner() } = Some(running.clone());
        SpinnerHandle { running }
    }

    pub fn choose_combat(&mut self, view: &GameView, prompt: &CombatPrompt) -> Action {
        answer_or_concede(|| self.choose_combat_screen(view, prompt))
    }

    fn choose_combat_screen(&mut self, view: &GameView, prompt: &CombatPrompt) -> Action {
        // A combat prompt with one legal answer never reaches the screen,
        // and never breaks pass mode either — there is nothing to decide.
        // One rule, shared with the other three seats (issue #517).
        if let Some(forced) = crate::forced_combat_answer(prompt) {
            return forced;
        }
        // Past here something is eligible, so the player is deciding: pass
        // mode ends whichever half of combat this is.
        self.pass_mode = None;
        match prompt {
            CombatPrompt::ChooseAttackers { .. } => Self::choose_attackers(view, prompt),
            CombatPrompt::ChooseBlockers { .. } => Self::choose_blockers(view, prompt),
        }
    }
}

impl CliPlayer {
    /// The oracle-text lines the CARDS panel should print, given that the
    /// panel prints its own keyword line above them and its own flashback
    /// line below.
    ///
    /// A line is dropped when the panel already says what it says. The old
    /// filter dropped only a line that was *exactly one* keyword name, so two
    /// common shapes printed twice in a ~22-column panel (issue #265):
    ///
    /// - a keyword line naming more than one keyword — Elite Inquisitor's
    ///   "First strike, vigilance" under the generated "First strike,
    ///   Vigilance";
    /// - the flashback cost, which every flashback card's oracle text carries
    ///   with its reminder text, under the generated "Flashback {cost}".
    ///
    /// Dropping the oracle's flashback line rather than the generated one
    /// takes the reminder text with it, which is what was eating Army of the
    /// Damned's whole card box.
    fn card_panel_oracle_lines(oracle_text: &str, has_flashback_line: bool) -> Vec<&str> {
        const KEYWORD_NAMES: &[&str] = &[
            "Flying", "First strike", "Double strike", "Trample", "Deathtouch",
            "Lifelink", "Vigilance", "Flash", "Reach", "Haste", "Defender",
            "Hexproof", "Intimidate", "Menace", "Indestructible",
        ];
        // Every comma-separated part is a keyword name, so the generated
        // keyword line above already carries the whole line.
        let all_keywords = |line: &str| {
            let mut parts = line.split(',').map(str::trim).filter(|p| !p.is_empty()).peekable();
            parts.peek().is_some()
                && parts.all(|p| {
                    let p = p.trim_end_matches('.');
                    KEYWORD_NAMES.iter().any(|kw| p.eq_ignore_ascii_case(kw))
                })
        };
        oracle_text
            .split('\n')
            .filter(|line| {
                let trimmed = line.trim();
                if all_keywords(trimmed) {
                    return false;
                }
                // The generated line below prints the cost without the
                // reminder text; only drop this when there is one.
                !(has_flashback_line
                    && trimmed.len() >= "flashback ".len()
                    && trimmed[.."flashback ".len()].eq_ignore_ascii_case("flashback "))
            })
            .collect()
    }
}

// Crate-visible for the fixtures `surface_parity.rs` replays against both
// surfaces.
#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use mtg_engine::engine::LegalActions;
    use mtg_engine::ids::PlayerId;
    use mtg_engine::types::ManaPool;

    /// The `rr` hot-reload chord is two plain `r`s. `r` then Ctrl-R (a
    /// readline reverse-search reflex) or Alt-r completed it, abandoned the
    /// game and ran `cargo build` in whatever directory the game was in
    /// (#1051); Shift-R never did.
    #[test]
    fn only_a_plain_r_completes_the_hot_reload_chord() {
        let key = |m: KeyModifiers| Event::Key(KeyEvent::new(KeyCode::Char('r'), m));
        assert!(is_plain_char(&key(KeyModifiers::NONE), 'r'));
        assert!(!is_plain_char(&key(KeyModifiers::CONTROL), 'r'));
        assert!(!is_plain_char(&key(KeyModifiers::ALT), 'r'));
        assert!(!is_plain_char(&key(KeyModifiers::CONTROL | KeyModifiers::SHIFT), 'r'));
        assert!(!is_plain_char(&Event::Key(KeyEvent::new(KeyCode::Char('R'), KeyModifiers::SHIFT)), 'r'));
        assert!(!is_plain_char(&Event::FocusGained, 'r'));
    }

    /// The payable-X line has to fit the panel and name both ends of the
    /// set, whatever shape the board gives it (#595, #318).
    #[test]
    fn the_payable_x_line_collapses_runs_and_keeps_both_ends() {
        // Every source makes one mana: a range, not a list.
        assert_eq!(describe_fundable_x(&[0, 1, 2, 3, 4, 5, 6, 7]), "0-7");
        assert_eq!(describe_fundable_x(&[0]), "0");
        assert_eq!(describe_fundable_x(&[0, 2]), "0, 2");
        // A discount pays the first three of X with no mana, then a 2/tap
        // rock: contiguous up to the discount, stepped after it.
        assert_eq!(describe_fundable_x(&[0, 1, 2, 3, 5, 7]), "0-3, 5, 7");
        // Twenty Sol Rings: too many to print, so it is capped — and the
        // ceiling, which is the value a player most wants, is still there.
        let many: Vec<u32> = (0..=20).map(|n| n * 2).collect();
        let line = describe_fundable_x(&many);
        assert!(str_cols(&line) <= 44, "the line must fit the panel: {line:?}");
        assert!(line.starts_with("0, 2, 4"), "the low end is stated: {line:?}");
        assert!(line.ends_with("\u{2026} 40"), "the ceiling is stated: {line:?}");
    }

    /// Issue #618: one Geistflame offered at seven targets is seven
    /// `CastSpell` actions and one spell auto-pass declines.
    #[test]
    fn auto_pass_counts_spells_not_targets() {
        let cast = |t: Target| Action::CastSpell {
            object_id: ObjectId(40), targets: vec![t], sacrifice: None, exile_count: None,
            exile_ids: vec![], alternative_cost: None, tap_plan: vec![],
        };
        let mut actions: Vec<Action> = (50..55).map(|id| cast(Target::Object(ObjectId(id)))).collect();
        actions.push(cast(Target::Player(mtg_engine::ids::PlayerId(0))));
        actions.push(cast(Target::Player(mtg_engine::ids::PlayerId(1))));
        actions.push(Action::PassPriority);
        assert_eq!(CliPlayer::declined_by_auto_pass(&actions), 1, "one spell, seven targets");

        let ability = |idx: usize, t: u64| Action::ActivateAbility {
            object_id: ObjectId(9), ability_index: idx, targets: vec![Target::Object(ObjectId(t))],
            tap_plan: vec![], sacrifice: None, x_value: None, source_card_id: None,
        };
        actions.extend([ability(0, 50), ability(0, 51), ability(1, 50),
            Action::PlayLand { object_id: ObjectId(12) }]);
        assert_eq!(CliPlayer::declined_by_auto_pass(&actions), 4,
            "a spell, two abilities of one permanent, and a land");
    }

    /// Issue #618: the notice is composed when it is SHOWN, and a menu shown
    /// because auto-pass stopped (at a break, or after the attack prompt
    /// switched it off) is not told auto-pass is on.
    #[test]
    fn the_auto_pass_notice_says_whether_it_is_still_on() {
        let on = CliPlayer::auto_pass_notice(1, true).expect("engaging is always said");
        assert!(on.starts_with("Auto-pass on"), "{on:?}");
        let off = CliPlayer::auto_pass_notice(1, false).expect("what it declined is still said");
        assert!(!off.contains("Auto-pass on") && !off.contains("passes to"),
            "a stopped auto-pass is not described as on: {off:?}");
        assert!(off.contains("stopped"), "{off:?}");
        assert_eq!(CliPlayer::auto_pass_notice(0, false), None, "nothing to say");
        // Wrapped at any width, no line begins with the "1." of Main Phase 1.
        for n in [0, 1, 7] {
            let text = CliPlayer::auto_pass_notice(n, true).unwrap();
            for width in 20..=120 {
                for line in CliPlayer::wrap_row(&text, width) {
                    assert!(!line.trim_start().starts_with("1."),
                        "width {width}: a line reads as a list item: {line:?}");
                }
            }
        }
    }

    /// Issue #629: Brain Weevil's "discards two cards" is two hand choices,
    /// and the first (four cards) went to the full-screen browser while the
    /// second (three) was a numbered menu. A hand choice is the menu at
    /// every size; the browser keeps the cards a player cannot see.
    #[test]
    fn one_discard_decision_is_one_widget_at_every_hand_size() {
        use mtg_engine::actions::ResolvedChoice;
        let picks = |n: u64| (1..=n).map(|id| Action::ResolveChoice {
            choice: ResolvedChoice::ChosenCard(ObjectId(id)) }).collect::<Vec<_>>();
        for (n, remaining) in [(4_u64, 2_usize), (3, 1), (7, 2), (12, 1)] {
            let mut l = legal(picks(n));
            l.resolution_prompt = Some(mtg_engine::state::ResolutionChoiceKind::ChooseCardFromHand {
                description: "Brain Weevil: choose a card to discard".into(),
                player: PlayerId(1),
                cards: (1..=n).map(ObjectId).collect(),
                discard_immediately: true,
                remaining,
            });
            assert!(!CliPlayer::uses_card_browser(&l),
                "a hand of {n} is answered from the menu, like every other pick of it");
        }
        // The browser is still what a search of more than three cards gets.
        assert!(CliPlayer::uses_card_browser(&legal(picks(4))));
        assert!(!CliPlayer::uses_card_browser(&legal(picks(3))));
    }

    /// Issue #613: Kessig Wolf Run's X prompt offered to "cancel the cast".
    /// It is an activation, and the engine logs it as one.
    #[test]
    fn the_x_prompt_names_what_cancelling_abandons() {
        assert_eq!(CliPlayer::x_funding_hint(2, false), "  X (0-2, c = cancel the cast, or concede) = ");
        assert_eq!(CliPlayer::x_funding_hint(3, true), "  X (0-3, c = cancel the activation, or concede) = ");
    }

    #[test]
    fn the_x_plan_wraps_and_keeps_the_creatures_it_taps() {
        // #938: one row, clipped, and the cut fell on the creatures, which
        // the allocator spends last.
        let line = "  X = 11: for X, tap Sol Ring, 4x Mountain, Forest, 2x Shimmering Grotto, 2x Avacyn's Pilgrim";
        let lines = CliPlayer::x_plan_lines(line, 40, usize::from(X_PLAN_ROWS));
        assert!(lines.len() > 1 && lines.len() <= usize::from(X_PLAN_ROWS), "{lines:?}");
        assert!(lines.iter().all(|l| str_cols(l) <= 40), "{lines:?}");
        assert!(lines.last().unwrap().contains("2x Avacyn's Pilgrim"), "the creatures are shown: {lines:?}");
        assert_eq!(lines.join(" ").split_whitespace().collect::<Vec<_>>(), line.split_whitespace().collect::<Vec<_>>(), "nothing lost");
        // A short plan is one row, and no room is no rows.
        assert_eq!(CliPlayer::x_plan_lines("  X = 1: for X, tap Forest", 40, 3), vec!["  X = 1: for X, tap Forest"]);
        assert!(CliPlayer::x_plan_lines(line, 40, 0).is_empty());
        // Past the rows it has, the last row is cut and says so.
        let two = CliPlayer::x_plan_lines(line, 30, 2);
        assert_eq!(two.len(), 2);
        assert!(two[1].ends_with('…') && str_cols(&two[1]) <= 30, "{two:?}");
    }

    /// Issue #845: the X prompt took a number and tapped lands it never
    /// named. The row under the reader says what the typed X spends, and
    /// says nothing for a line that is not a payable X.
    #[test]
    fn the_x_prompt_says_what_the_typed_x_taps() {
        use mtg_engine::funding::{FundingCategory, FundingGroup, FundingOptions};
        let group = |name: &str, ids: &[u64]| FundingGroup {
            name: name.into(), category: FundingCategory::Lands, mana_per_tap: 1,
            source_ids: ids.iter().map(|&i| ObjectId(i)).collect(), colors_produced: vec![],
        };
        let options = FundingOptions {
            pool: std::collections::BTreeMap::new(),
            groups: vec![group("Nephalia Drownyard", &[16]), group("Island", &[1, 5, 6])],
            max_x: 4, x_discount: 0, pool_order: vec![], pool_keep: std::collections::BTreeMap::new(),
        };
        assert_eq!(CliPlayer::x_plan_row(&options, "1"), "  X = 1: for X, tap Nephalia Drownyard");
        assert_eq!(CliPlayer::x_plan_row(&options, "3 "), "  X = 3: for X, tap Nephalia Drownyard, 2x Island");
        assert_eq!(CliPlayer::x_plan_row(&options, "0"), "  X = 0: nothing for X");
        for nothing in ["", "5", "x", "-1"] {
            assert_eq!(CliPlayer::x_plan_row(&options, nothing), "", "{nothing:?}");
        }
    }

    /// One equip label per Champion, differing only in whom it targets and

    /// whom it sacrifices.
    fn hauberk_row(target: u64, sacrifice: u64) -> MenuLabel {
        MenuLabel {
            text: format!(
                "Demonmail Hauberk (your): Equip—Sacrifice a creature targeting Champion of the Parish {t}/{t} (your), sacrificing Champion of the Parish {s}/{s} (your)",
                t = target, s = sacrifice),
            ids: vec![7, target, sacrifice],
            anchors: Vec::new(),
        }
    }

    /// Everything the row said, with the line breaks taken back out — what
    /// a wrapped row must always equal (issue #318).
    fn unwrapped(lines: &[String]) -> String {
        lines.join(" ")
    }

    /// Issue #258, then #318: eight Demonmail Hauberk equips that differ only
    /// in which Champion they target rendered as two byte-identical lines,
    /// because a clip has to lose something and lost the target. Wrapped,
    /// every row is whole: each line fits the pane, and the lines of a row
    /// read back to exactly the row.
    #[test]
    fn a_wrapped_row_fits_the_pane_and_loses_nothing() {
        let rows: Vec<MenuLabel> = (1..=4).flat_map(|t| (1..=2).map(move |s| hauberk_row(t, s)))
            .collect();
        assert_eq!(rows.len(), 8);

        let wrapped = CliPlayer::wrap_menu_rows(&rows, 113);
        for (row, lines) in rows.iter().zip(&wrapped) {
            assert!(lines.len() >= 2, "the row is wider than 113 columns: {lines:?}");
            for line in lines {
                assert!(str_cols(line) <= 113, "a line overflows the panel: {line:?}");
            }
            assert_eq!(unwrapped(lines), row.full(), "nothing is cut");
        }
        let mut texts: Vec<String> = wrapped.iter().map(|l| unwrapped(l)).collect();
        texts.sort();
        texts.dedup();
        assert_eq!(texts.len(), 8, "eight different equips, eight different rows");
    }

    /// Issue #257: rows that name different objects must be tellable apart,
    /// and rows that name the SAME objects must stay alike, or #54's
    /// collapse of interchangeable duplicates is undone. Nothing is clipped
    /// now, so the only collision left is two rows that genuinely read the
    /// same — a Stake against two identical tokens — and the id settles it.
    #[test]
    fn colliding_menu_rows_are_told_apart_by_object_id() {
        let stake = |target: u64| MenuLabel {
            text: "Wooden Stake (your): Equip targeting Zombie 2/2 (opp)".to_string(),
            ids: vec![7, target],
            anchors: Vec::new(),
        };
        let texts = CliPlayer::menu_row_texts(&[stake(3), stake(4)]);
        assert_ne!(texts[0], texts[1], "different targets, different rows: {texts:#?}");
        assert!(texts[0].ends_with("(#3)") && texts[1].ends_with("(#4)"),
            "told apart by object id: {texts:#?}");

        let same = CliPlayer::menu_row_texts(&[stake(3), stake(3)]);
        assert_eq!(same[0], same[1],
            "the same offer twice is one row twice, not two numbered ones");
        let distinct = CliPlayer::menu_row_texts(&[hauberk_row(3, 1), hauberk_row(4, 1)]);
        assert!(!distinct[0].contains('#'),
            "rows that already read differently get no id: {distinct:#?}");
    }

    /// A pane too narrow for a word cuts the word at the column and carries
    /// the rest down — it does not drop it. Every character of the row is on
    /// the screen somewhere.
    #[test]
    fn a_narrow_pane_wraps_and_keeps_every_character() {
        for width in [10usize, 4, 1] {
            let lines = CliPlayer::wrap_row(&hauberk_row(3, 1).full(), width);
            for line in &lines {
                assert!(str_cols(line) <= width, "width {width}: a line overflows: {line:?}");
            }
            let squashed: String = lines.concat().replace(' ', "");
            assert_eq!(squashed, hauberk_row(3, 1).full().replace(' ', ""),
                "width {width}: every character survives");
        }
    }

    /// Issue #109 in the menu: counting chars let a wide-character label
    /// overflow the panel and paint over the CARDS pane beside it (#53). The
    /// wrap measures display columns.
    #[test]
    fn the_menu_wrap_measures_display_columns_not_chars() {
        let wide = "四人日本語のカード名がとても長い場合のテスト";
        assert!(wide.chars().count() < str_cols(wide), "test precondition: wide chars");
        let lines = CliPlayer::wrap_row(wide, 20);
        assert!(lines.len() >= 3, "{lines:?}");
        for line in &lines {
            assert!(str_cols(line) <= 20, "a line overflows the panel: {line:?}");
        }
        assert_eq!(lines.concat(), wide);
    }

    /// Issue #318, the repro: at 100 columns the middle panel gives a
    /// three-card bottoming row 52 columns, and 14 of the 25 rows clipped to
    /// 5 identical lines. Wrapped, all 25 are whole and distinct, and a row
    /// breaks after a card — after the comma — so each line ends on a name.
    #[test]
    fn the_bottoming_menu_of_issue_318_reads_whole_at_100_columns() {
        let hand = ["Disciple of Griselbrand", "Curse of Death's Hold", "Charmbreaker Devils",
                    "Kessig Cagebreakers", "Geist of Saint Traft", "Hollowhenge Scavenger"];
        let mut rows: Vec<MenuLabel> = Vec::new();
        for a in 0..hand.len() {
            for b in a + 1..hand.len() {
                for c in b + 1..hand.len() {
                    rows.push(MenuLabel::plain(format!("Bottom {}, {}, {}", hand[a], hand[b], hand[c])));
                }
            }
        }
        assert_eq!(rows.len(), 20);

        let wrapped = CliPlayer::wrap_menu_rows(&rows, 52);
        let mut seen = std::collections::HashSet::new();
        for (row, lines) in rows.iter().zip(&wrapped) {
            for line in lines {
                assert!(str_cols(line) <= 52, "a line overflows the panel: {line:?}");
            }
            assert_eq!(unwrapped(lines), row.full(), "nothing is cut");
            assert!(seen.insert(unwrapped(lines)), "distinct rows stay distinct");
            // Every line but the last ends on a whole card.
            for line in &lines[..lines.len() - 1] {
                assert!(line.ends_with(','), "a list breaks after an item: {line:?}");
            }
        }
    }

    /// The break falls after the last comma that fits, or, with no comma in
    /// reach, at the last space — and a single word wider than the pane is
    /// cut at the column rather than pushing the frame apart.
    #[test]
    fn a_row_breaks_after_a_comma_before_it_breaks_at_a_space() {
        assert_eq!(CliPlayer::wrap_row("Bottom Forest, Island, Swamp", 22),
            vec!["Bottom Forest, Island,", "Swamp"]);
        assert_eq!(CliPlayer::wrap_row("Bottom Forest, Island, Swamp", 16),
            vec!["Bottom Forest,", "Island, Swamp"]);
        assert_eq!(CliPlayer::wrap_row("Cast Brimstone Volley targeting Opponent", 24),
            vec!["Cast Brimstone Volley", "targeting Opponent"]);
        assert_eq!(CliPlayer::wrap_row("Pass priority", 40), vec!["Pass priority"]);
        assert_eq!(CliPlayer::wrap_row("abcdefghij", 4), vec!["abcd", "efgh", "ij"]);
        assert_eq!(CliPlayer::wrap_row("", 10), vec![""], "an empty row is one empty line");
        assert_eq!(CliPlayer::wrap_row("anything at all", 0), vec!["anything at all"],
            "no width is no wrapping, not an endless loop");
    }

    /// The menu tells two same-named creatures apart by id (#612), so the
    /// board has to print that id wherever the two rows differ — or "tap
    /// Grizzly Bears (#45)" cannot be matched to the Bears holding the
    /// Torch (issue #634). Identical rows still collapse with no id, and a
    /// creature nothing shares a name with gets none.
    #[test]
    fn a_same_named_creature_on_its_own_row_carries_its_id() {
        let plain_a = creature(45, "Grizzly Bears", 0);
        let plain_b = creature(46, "Grizzly Bears", 0);
        let mut armed = creature(47, "Grizzly Bears", 0);
        armed.tapped = true;
        let priest = creature(55, "Avacynian Priest", 0);
        let all = [&plain_a, &plain_b, &armed, &priest];
        let refs: Vec<&&PermanentView> = all.iter().collect();
        let rows = CliPlayer::creature_rows(&refs, &HashMap::new(), PlayerId(1));
        let heads: Vec<(usize, &str)> = rows.iter().map(|(n, p)| (*n, p.0.as_str())).collect();
        assert_eq!(heads[0].0, 2);
        assert!(!heads[0].1.contains('#'), "interchangeable copies need no id: {heads:?}");
        assert!(heads[1].1.ends_with("(#47)"), "{heads:?}");
        assert!(!heads[2].1.contains('#'), "a unique name needs no id: {heads:?}");
    }

    /// #740: a stolen creature merged into its controller's own copies once
    /// its `[S]` cleared ("5x Vampire Interloper"), though it is its owner's
    /// and goes back when the control effect ends.
    #[test]
    fn a_stolen_creature_is_not_counted_among_its_controllers_copies() {
        let mine: Vec<PermanentView> = [71, 75, 77, 79].iter().map(|&id| creature(id, "Vampire Interloper", 1)).collect();
        let mut stolen = creature(22, "Vampire Interloper", 1);
        stolen.owner = PlayerId(0);
        let all: Vec<&PermanentView> = mine.iter().chain(std::iter::once(&stolen)).collect();
        let refs: Vec<&&PermanentView> = all.iter().collect();
        let rows = CliPlayer::creature_rows(&refs, &HashMap::new(), PlayerId(1));
        let heads: Vec<(usize, &str)> = rows.iter().map(|(n, p)| (*n, p.0.as_str())).collect();
        assert_eq!(heads.len(), 2, "{heads:?}");
        assert_eq!(heads[0].0, 4, "{heads:?}");
        assert_eq!(heads[1].0, 1, "{heads:?}");
        assert!(heads[1].1.ends_with("(#22)"), "the stolen one is told apart by id: {heads:?}");
        // And it says whose it is, on the row and in the `i` list, from
        // either seat; its controller's own say nothing.
        assert!(rows[1].1.2.contains("[owned by opp]"), "{:?}", rows[1]);
        assert!(!rows[0].1.2.contains("owned by"), "{:?}", rows[0]);
        let theirs = CliPlayer::creature_rows(&refs, &HashMap::new(), PlayerId(0));
        assert!(theirs[1].1.2.contains("[owned by you]"), "{:?}", theirs[1]);
        assert!(CliPlayer::inspect_row(&stolen, 4, PlayerId(1)).contains("[owned by opp]"));
        assert!(!CliPlayer::inspect_row(&mine[0], 0, PlayerId(1)).contains("owned by"));
    }

    /// #740's other half: a stolen land, artifact or enchantment was counted
    /// with its controller's own copies — the lands line grouped by name
    /// and the other rows by their text — so "3x Forest" held a Forest
    /// that goes back to the opponent. Each now stands apart, saying whose
    /// it is.
    #[test]
    fn a_stolen_land_artifact_or_enchantment_is_not_counted_among_its_controllers_copies() {
        let you = PlayerId(0);
        let kind = |id: u64, name: &str, t: CardType, owner: u8| {
            let mut p = creature(id, name, 0);
            p.card_types = vec![t];
            p.power = None; p.toughness = None;
            p.effective_power = None; p.effective_toughness = None;
            p.owner = PlayerId(owner);
            p
        };
        let forests = [kind(1, "Forest", CardType::Land, 0), kind(2, "Forest", CardType::Land, 0),
                       kind(3, "Forest", CardType::Land, 1)];
        let lands: Vec<&PermanentView> = forests.iter().collect();
        let groups = CliPlayer::land_groups(&lands, you);
        assert_eq!(groups, vec![("Forest", "", 2, 0), ("Forest", " [owned by opp]", 1, 0)]);

        let all = [kind(10, "Blazing Torch", CardType::Artifact, 0), kind(11, "Blazing Torch", CardType::Artifact, 1),
                   kind(12, "Travel Preparations", CardType::Enchantment, 0),
                   kind(13, "Travel Preparations", CardType::Enchantment, 1)];
        let side: Vec<&PermanentView> = all.iter().collect();
        let rows = CliPlayer::battlefield_rows(&side, Color::Green, 80, &all, true, you);
        let texts: Vec<&str> = rows.iter().filter_map(|r| match r { BfRow::Line(_, t, _) => Some(t.as_str()), BfRow::Lands(_) => None }).collect();
        assert_eq!(texts.len(), 4, "nothing stolen is counted with its controller's own: {texts:?}");
        assert_eq!(texts.iter().filter(|t| t.contains("[owned by opp]")).count(), 2, "{texts:?}");
        assert!(texts.iter().all(|t| !t.contains("2x")), "{texts:?}");
    }

    /// An activation cost's commas are not list separators: breaking at
    /// one split `{1},` from `{T}: …` and left most of the line empty
    /// (issue #633). The list commas after the cost still break.
    #[test]
    fn a_row_does_not_break_inside_an_activation_cost() {
        let row = "3: Avacynian Priest 1/2 (your) (#55): {1}, {T}: Tap target non-Human creature \
(tap Plains (your)) targeting Grizzly Bears 2/2 (opp)";
        let lines = CliPlayer::wrap_row(row, 60);
        assert_eq!(lines[0], "3: Avacynian Priest 1/2 (your) (#55): {1}, {T}: Tap target", "{lines:?}");
        let row = "Skirsdag High Priest (your): Morbid — {T}, Tap two untapped creatures you \
control: Create a 5/5 black Demon";
        let lines = CliPlayer::wrap_row(row, 50);
        assert!(!lines[0].ends_with("{T},"), "{lines:?}");
        assert_eq!(CliPlayer::wrap_row("Kessig Wolf Run: {X}{R}{G}, {T}: pump (tap Mountain (your), Forest (your))", 66),
            vec!["Kessig Wolf Run: {X}{R}{G}, {T}: pump (tap Mountain (your),", "Forest (your))"]);
    }

    /// Issue #701: a card name's own comma is not a place to break a row
    /// when a space much further along fits. "6: Mikaeus," on a row of its
    /// own split the name and left the line nearly empty.
    #[test]
    fn a_row_does_not_break_at_a_comma_inside_a_card_name() {
        let row = "6: Mikaeus, the Lunarch 2/2 (your): {T}, Remove a +1/+1 counter: \
+1/+1 counter on each other creature you control";
        for width in [70, 76, 100] {
            let lines = CliPlayer::wrap_row(row, width);
            assert!(lines[0].starts_with("6: Mikaeus, the Lunarch"), "at {width}: {lines:?}");
            assert!(lines.iter().all(|l| str_cols(l) <= width), "at {width}: {lines:?}");
        }
        let lines = CliPlayer::wrap_row("5: Grimgrin, Corpse-Born 5/5 (your) [doesn't untap during its \
controller's untap step] (can block: 0 1)", 76);
        assert!(lines[0].starts_with("5: Grimgrin, Corpse-Born 5/5"), "{lines:?}");
    }

    /// The lands line either shows every entry or ends with a "+N more"
    /// that fits — never a list that stops short with nothing to say so
    /// (issue #680). The board is the issue's: at the width where all but
    /// Moorland Haunt fit and ", +1 more" did not, the Haunt vanished.
    #[test]
    fn the_lands_line_always_says_what_it_left_out() {
        let names = ["2x Forest", "2x Mountain", "1x Plains", "1x Island",
            "1x Kessig Wolf Run", "1x Gavony Township", "1x Moorland Haunt"];
        let lens: Vec<usize> = names.iter().enumerate()
            .map(|(i, n)| n.chars().count() + if i > 0 { 2 } else { 0 }).collect();
        let prefix = "  Lands: ".chars().count();
        let full = prefix + lens.iter().sum::<usize>();
        for max_w in 20..=full + 5 {
            let shown = CliPlayer::lands_that_fit(prefix, &lens, max_w);
            let used = prefix + lens[..shown].iter().sum::<usize>();
            if shown == lens.len() {
                assert!(full <= max_w, "width {max_w}");
                continue;
            }
            let sep = if shown > 0 { 2 } else { 0 };
            let more = sep + format!("+{} more", lens.len() - shown).chars().count();
            assert!(used + more <= max_w, "width {max_w}: {shown} shown, marker does not fit");
            // And no more was dropped than the marker needed.
            let next = used + lens[shown];
            let next_more = 2 + format!("+{} more", lens.len() - shown - 1).chars().count();
            assert!(shown + 1 == lens.len() || next + next_more > max_w,
                "width {max_w}: one more entry and its marker would have fit");
        }
        // The issue's case: all but the Haunt fit, and ", +1 more" after them does not.
        let w = prefix + lens[..6].iter().sum::<usize>() + 4;
        assert_eq!(CliPlayer::lands_that_fit(prefix, &lens, w), 5);
    }

    /// A three-part cost has a second comma before its colon; the first is
    /// still inside the cost and must not break the row (issue #681).
    #[test]
    fn a_row_does_not_break_inside_a_three_part_cost() {
        for (row, width) in [
            ("3: Moorland Haunt (your): {W}{U}, {T}, Exile a creature from graveyard: Create 1/1 \
white Spirit with flying (tap Plains (your), Island (your))", 92),
            ("3: Grimoire of the Dead (your): {1}, {T}, Discard a card: Put a study counter on \
Grimoire (tap Swamp (your))", 92),
            ("2: Skirsdag Cultist 2/2 (your): {R}, {T}, Sacrifice a creature: Deal 2 damage to \
any target (tap Mountain (your))", 92),
        ] {
            let lines = CliPlayer::wrap_row(row, width);
            assert!(lines[0].contains("{T},") && lines[0].len() > 60, "{lines:?}");
            assert!(lines.iter().all(|l| str_cols(l) <= width), "{lines:?}");
        }
        // A list after the cost still breaks at its commas.
        assert_eq!(CliPlayer::wrap_row("X: {1}, {T}, Pay 1 life: pump (tap Mountain (your), Forest (your))", 52),
            vec!["X: {1}, {T}, Pay 1 life: pump (tap Mountain (your),", "Forest (your))"]);
    }

    /// Marking cards is toggling, and the idle key confirms rather than
    /// choosing something (#123).
    #[test]
    fn a_card_set_is_marked_by_number_and_confirmed_by_enter() {
        use SetInput::*;
        assert!(matches!(CliPlayer::parse_card_set_input("", 7, false), Confirm));
        assert!(matches!(CliPlayer::parse_card_set_input("   ", 7, false), Confirm));
        assert!(matches!(CliPlayer::parse_card_set_input("3", 7, false), Toggle(ref v) if *v == vec![3]));
        assert!(matches!(CliPlayer::parse_card_set_input("0 2, 5", 7, false), Toggle(ref v) if *v == vec![0, 2, 5]));
        // Toggling the same card twice in one line is two toggles, which is
        // what "toggle" means — not an error and not a set-union.
        assert!(matches!(CliPlayer::parse_card_set_input("2 2", 7, false), Toggle(ref v) if *v == vec![2, 2]));
        assert!(matches!(CliPlayer::parse_card_set_input("a", 7, false), All));
        assert!(matches!(CliPlayer::parse_card_set_input("none", 7, false), None));
        assert!(matches!(CliPlayer::parse_card_set_input("g", 7, false), Pane('g')));
        // #1017: a number past usize is out of range, as 7 is, not "not a
        // number"; a word still is not a number.
        assert!(matches!(CliPlayer::parse_card_set_input("99999999999999999999", 7, false),
            Invalid(ref m) if m.contains("out of range") && m.contains("0-6")));
        assert!(matches!(CliPlayer::parse_card_set_input("7", 7, false), Invalid(ref m) if m.contains("out of range")));
        assert!(matches!(CliPlayer::parse_card_set_input("x", 7, false), Invalid(ref m) if m.contains("not a number")));
        // The same for the damage-division amount and the ordering screen.
        assert!(matches!(CliPlayer::parse_amount_input("99999999999", 1, 4, 1),
            AmountInput::Invalid(ref m) if m.contains("more than is left") && m.contains("at most 4")));
        assert!(matches!(CliPlayer::parse_amount_input("x", 1, 4, 1), AmountInput::Invalid(ref m) if m.contains("not a number")));
        assert!(matches!(CliPlayer::parse_order_input("99999999999999999999", 3),
            OrderInput::Invalid(ref m) if m.contains("out of range") && m.contains("0-2")));
        assert!(matches!(CliPlayer::parse_card_set_input("m", 7, false), NextPage));
        assert!(matches!(CliPlayer::parse_card_set_input("p", 7, false), PrevPage));
        match CliPlayer::parse_card_set_input("7", 7, false) {
            Invalid(why) => assert!(why.contains("numbered 0-6"), "{why}"),
            other => panic!("out of range is refused, got {other:?}"),
        }
        match CliPlayer::parse_card_set_input("two", 7, false) {
            Invalid(why) => assert!(why.contains("not a number"), "{why}"),
            other => panic!("a word is refused, got {other:?}"),
        }
        // `c` abandons a choice that may be abandoned — an additional cost
        // — and is just a word at one that may not.
        assert!(matches!(CliPlayer::parse_card_set_input("c", 7, true), Cancel));
        assert!(matches!(CliPlayer::parse_card_set_input("cancel", 7, true), Cancel));
        assert!(matches!(CliPlayer::parse_card_set_input("c", 7, false), Invalid(_)));
    }

    /// A horizontal rule carries a label and nothing that has to be read.
    #[test]
    fn a_rule_is_one_line_and_the_question_goes_under_it() {
        // Short enough to be the rule's own label.
        assert_eq!(CliPlayer::rule_title("MAIN PHASE 1", 60), ("MAIN PHASE 1".into(), None));
        assert_eq!(CliPlayer::rule_title("BOTTOM 3 CARDS AFTER MULLIGAN", 60),
            ("BOTTOM 3 CARDS AFTER MULLIGAN".into(), None));

        // The card-prompt convention: the source names the rule, the
        // question goes below it.
        let long = "Delver of Secrets: reveal Delver of Secrets from the top of your \
library? (not an instant or sorcery — no transform)";
        let (title, detail) = CliPlayer::rule_title(long, 60);
        assert_eq!(title, "Delver of Secrets");
        assert_eq!(detail.as_deref(), Some("reveal Delver of Secrets from the top of your library? (not an instant or sorcery — no transform)"));
        assert!(str_cols(&title) <= 60, "the label fits the rule: {title:?}");

        // A heading with no name in front of it is labelled by kind rather
        // than cut in half, and the whole of it goes below.
        let bare = "choose a card to discard, then another, and then explain \
yourself at some considerable length";
        let (title, detail) = CliPlayer::rule_title(bare, 40);
        assert_eq!(title, "CHOICE");
        assert_eq!(detail.as_deref(), Some(bare));

        // And a name that is itself too long for the rule does not become
        // the label.
        let (title, _) = CliPlayer::rule_title(
            "Some Extremely Long Card Name That Runs On: do a thing", 20);
        assert_eq!(title, "CHOICE");
    }

    /// A rule's remainder and the screen's own question are two sentences,
    /// and they are punctuated as two (issue #575). The exile-from-graveyard
    /// screen read "…to exile from your graveyard Mark 1 of the 1 cards
    /// below to exile." — the remainder ran straight into the question.
    #[test]
    fn a_rule_remainder_ends_before_the_question_begins() {
        // The verbatim #575 case: `rule_title` splits Corpse Lunge's
        // description, and the remainder gets a full stop of its own.
        let (title, detail) = CliPlayer::rule_title(
            "Corpse Lunge: choose exactly 1 creature to exile from your graveyard", 60);
        assert_eq!(title, "Corpse Lunge");
        let question = CliPlayer::question_after(
            detail, &CliPlayer::set_question(1, 1, 1, "cards below to exile"));
        assert_eq!(question,
            "choose exactly 1 creature to exile from your graveyard. \
Mark 1 of the 1 cards below to exile.");
        assert!(!question.contains("graveyard Mark"),
            "the two sentences run together: {question:?}");

        // Punctuation the remainder already ends a sentence with is not
        // doubled, and a trailing comma is replaced rather than appended to.
        assert_eq!(CliPlayer::question_after(Some("pick one of these.".into()), "Mark 1."),
            "pick one of these. Mark 1.");
        assert_eq!(CliPlayer::question_after(Some("which of these?".into()), "Mark 1."),
            "which of these? Mark 1.");
        assert_eq!(CliPlayer::question_after(Some("choose one:".into()), "Mark 1."),
            "choose one: Mark 1.");
        assert_eq!(CliPlayer::question_after(Some("first this,".into()), "Mark 1."),
            "first this. Mark 1.");

        // No remainder, or one that is only punctuation, leaves the
        // question exactly as it was — no leading space, no bare stop.
        assert_eq!(CliPlayer::question_after(None, "Mark 1."), "Mark 1.");
        assert_eq!(CliPlayer::question_after(Some("  ,".into()), "Mark 1."), "Mark 1.");
    }

    /// The rows that describe a menu — the paging marker and the hint line —
    /// are kept inside the panel by wrapping, not by cutting. Every
    /// continuation lines up under the first line's own indent.
    #[test]
    fn the_chrome_under_a_menu_wraps_inside_the_panel() {
        let hints = "  [/=search] [d=deck] [l=log] [g=gy] [e=exile] [s=stack] [m/p=page]";
        let lines = CliPlayer::wrap_indented(hints, 64);
        assert!(lines.len() > 1, "67 columns of hints do not fit 64: {lines:?}");
        assert!(lines.iter().all(|l| str_cols(l) <= 64), "nothing overflows: {lines:?}");
        assert!(lines.iter().all(|l| l.starts_with("  ")), "the indent is kept: {lines:?}");
        assert!(lines.iter().all(|l| !l.trim_end().ends_with('=')),
            "a key is never cut in half: {lines:?}");
        assert_eq!(lines.concat().split_whitespace().collect::<Vec<_>>(),
            hints.split_whitespace().collect::<Vec<_>>(),
            "and every key survives, which clipping is exactly what did not");

        // A marker measures the same whichever page it ends up describing,
        // so a page can reserve its rows before choosing one.
        let marker = CliPlayer::page_marker(0, 17, 24, MENU_PAGE_KEYS);
        assert_eq!(marker,
            "  \u{2026} showing 0-16 of 0-24 \u{2014} m/p = next/prev page (any number works)");
        assert_eq!(CliPlayer::wrap_indented(&marker, 64).len(),
            CliPlayer::marker_lines(24, MENU_PAGE_KEYS, 64),
            "what is reserved is what is drawn");
        assert_eq!(CliPlayer::marker_lines(24, MENU_PAGE_KEYS, 200), 1,
            "and a wide pane needs one row");

        // The reserve reaches the pager: a two-line marker takes two rows
        // off the budget, not one.
        assert_eq!(CliPlayer::menu_page_lines(&[1; 10], 6, 0, 1), (0, 5, true));
        assert_eq!(CliPlayer::menu_page_lines(&[1; 10], 6, 0, 2), (0, 4, true));
    }

    /// Issue #350: the turn/phase header and the two life-stat lines are
    /// bounded by the panel they are drawn in, like every other row in
    /// `render_paged`.
    ///
    /// 100 columns is the worst common width, and worse than 80: the CARDS
    /// gutter switches on at exactly `w >= 100`, so the middle panel drops
    /// from 63 columns to 58 — one column narrower than the longest turn-1
    /// header. Unbounded, the tail ran past the border and the terminal
    /// soft-wrapped it onto the STACK/LOG pane below.
    #[test]
    fn the_header_and_stat_lines_fit_the_panel_they_are_drawn_in() {
        let panel = CliPlayer::middle_panel_width_at(100);
        assert_eq!(panel, 58, "the width the issue was captured at");

        // Turn 1, not your turn: " … (you are p0, on the draw)", the case
        // from the repro, and one column too wide for the panel.
        let v = view(Step::Untap, 1, false);
        let status = CliPlayer::status_text(&v, CliPlayer::step_name(&v));
        assert_eq!(status, " Turn 1 - Untap | Opponent's turn (you are p0, on the draw)");
        assert!(str_cols(&status) > panel,
            "test precondition: {} columns of header in a {panel}-column panel",
            str_cols(&status));
        assert!(str_cols(&CliPlayer::header_runs(&status, "", panel).concat()) <= panel);

        // The header gets longer during ordinary play, and the pass-mode
        // label rides after it on the same row: the bound is on the row, so
        // the pair cannot overrun together.
        let v = view(Step::Cleanup, 12, false);
        let status = CliPlayer::status_text(&v, CliPlayer::step_name(&v));
        assert_eq!(status, " Turn 12 - Cleanup (Discard to 7) | Opponent's turn (you are p0)");
        let row = CliPlayer::header_runs(&status, " [passing to end of turn]", panel);
        assert!(str_cols(&row.concat()) <= panel,
            "status plus pass label fits: {row:?}");
        assert!(row[1].is_empty(),
            "a header that already spends the budget leaves the label nothing: {row:?}");

        // A label that does fit is kept whole, after the run before it.
        let short = CliPlayer::header_runs(" Turn 2 - Draw | Your turn (you are p0)", " [auto-pass]", panel);
        assert_eq!(short[1], " [auto-pass]", "a label that fits is not cut: {short:?}");
        assert!(str_cols(&short.concat()) <= panel);

        // The two life-stat lines are one run each, and the widest of them
        // fits once bounded.
        for stats in ["▸ Opp: 20hp  53lib  0gy  0ex  7hand  0cast",
                      "  You: 20hp  53lib  0gy  0ex  7hand  0cast"] {
            assert!(str_cols(&clip_cols(stats, panel)) <= panel, "{stats:?}");
        }
        // At the narrow widths in the matrix they are genuinely cut, which is
        // the point: cut inside the panel beats wrapped onto the pane below.
        let narrow = CliPlayer::middle_panel_width_at(40);
        let cut = clip_cols("▸ Opp: 20hp  53lib  0gy  0ex  7hand", narrow);
        assert!(str_cols(&cut) <= narrow, "{cut:?} in {narrow} columns");
        assert!(cut.starts_with("▸ Opp:"), "the head is what survives: {cut:?}");
    }

    /// Issue #832: what this turn has done that no zone shows — a creature
    /// died (morbid), and how many spells each side cast (werewolves) — is
    /// on screen, and the rule that carries the death fits its panel.
    #[test]
    fn the_screen_says_what_this_turn_has_done() {
        let mut v = view(Step::PrecombatMain, 5, true);
        v.spells_cast_this_turn = vec![(PlayerId(0), 1), (PlayerId(1), 2)];
        assert_eq!(CliPlayer::spells_cast_this_turn(&v, true), 1);
        assert_eq!(CliPlayer::spells_cast_this_turn(&v, false), 2);

        let quiet = CliPlayer::battlefield_rule(&v, 58);
        assert!(quiet.starts_with("─── BATTLEFIELD ─"), "{quiet}");
        v.creature_died_this_turn = true;
        for width in [58, 30, 12] {
            let rule = CliPlayer::battlefield_rule(&v, width);
            assert!(str_cols(&rule) <= width, "{rule:?} in {width} columns");
        }
        assert!(CliPlayer::battlefield_rule(&v, 58).contains("(a creature died this turn)"));

        // #953: an effect in force for the rest of the turn rides on the
        // rule by its source, closed or cut to the pane like the rest.
        v.turn_effects = vec!["Moonmist: combat damage that would be dealt this turn by creatures other than \
Wolves or Werewolves is prevented".into()];
        assert!(CliPlayer::battlefield_rule(&v, 90)
            .contains("(Moonmist in force; a creature died this turn)"), "{}", CliPlayer::battlefield_rule(&v, 90));
        // At a 100-column terminal's 58-column pane, the effect survives the cut.
        assert!(CliPlayer::battlefield_rule(&v, 58).contains("Moonmist in force"), "{}", CliPlayer::battlefield_rule(&v, 58));
        for width in [90, 58, 30, 12] {
            let rule = CliPlayer::battlefield_rule(&v, width);
            assert!(str_cols(&rule) <= width, "{rule:?} in {width} columns");
        }
    }

    /// #993's review: cut from the end, a second effect lost its tail with
    /// no count and the death after it went entirely. Fitted as a whole,
    /// every effect is named or counted and the death is always said.
    #[test]
    fn the_battlefield_rule_names_or_counts_every_effect_and_keeps_the_death() {
        let mut v = view(Step::PrecombatMain, 5, true);
        v.creature_died_this_turn = true;
        v.turn_effects = vec!["Moonmist: prevented".into(), "Rally the Peasants: +2/+0".into(), "Spare from Evil: protection".into()];
        let full = CliPlayer::battlefield_rule(&v, 140);
        assert!(full.contains("(Moonmist in force; Rally the Peasants in force; Spare from Evil in force; a creature died this turn)"), "{full}");
        for width in [90, 58, 40] {
            let rule = CliPlayer::battlefield_rule(&v, width);
            assert!(str_cols(&rule) <= width, "{rule:?} in {width} columns");
            assert!(rule.contains("died"), "the death is dropped at {width}: {rule:?}");
            let named = ["Moonmist", "Rally the Peasants", "Spare from Evil"].iter().filter(|s| rule.contains(*s)).count();
            // "Moonmist +2 in force" or "3 in force": the number before "in force".
            let lead = |t: &str| t.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<usize>().ok();
            let counted = rule.split_once('+').and_then(|(_, t)| lead(t))
                .or_else(|| rule.split_once('(').and_then(|(_, t)| lead(t)))
                .unwrap_or(0);
            assert_eq!(named + counted, 3, "every effect named or counted at {width}: {rule:?}");
        }
    }

    /// Issue #352: a combat prompt's creature list is the content the prompt
    /// exists to show, so the board above gives up rows for it rather than
    /// the list being budgeted out of existence below it.
    ///
    /// At 70x20 DECLARE ATTACKERS printed "Eligible attackers:" with nothing
    /// under it — and still took an irreversible declaration — because the
    /// bottom anchor from #260 inferred its floor from `actions.is_some()`,
    /// which is false for a prompt that draws its own list.
    #[test]
    fn a_combat_prompt_reserves_the_rows_its_list_needs() {
        // One line of list is reserved whenever there is anything to list,
        // and none when there is not: an empty prompt does not push the board
        // off for a row it will not draw.
        assert_eq!(CliPlayer::list_floor(0, 20), 0);
        assert_eq!(CliPlayer::list_floor(1, 20), 1);
        assert_eq!(CliPlayer::list_floor(8, 20), 2);
        // A pane too short for an eighth still keeps one (#774).
        assert_eq!(CliPlayer::list_floor(8, 7), 1);

        // A pane with room to spare leaves the board where it ended.
        assert_eq!(CliPlayer::prompt_block_row(12, 45, 8), 12,
            "no anchoring when the block already fits");
        // A pane without room pulls the block up to fit, over the board.
        assert_eq!(CliPlayer::prompt_block_row(16, 20, 8), 12);
        // And a block taller than the whole pane starts at the top rather
        // than underflowing.
        assert_eq!(CliPlayer::prompt_block_row(4, 5, 9), 0);

        // The 70x20 case: DECLARE ATTACKERS over two eligible creatures. The
        // heading, one creature, the marker and the furniture below it —
        // hint lines, the prompt row and the refusal row under it.
        let panel = CliPlayer::middle_panel_width_at(70);
        let hint_lines = CliPlayer::wrap_indented(&viewer_hints('p'), panel).len();
        let marker_h = CliPlayer::marker_lines(1, MENU_PAGE_KEYS, panel);
        let reserve = 1 + CliPlayer::list_floor(2, 20) + marker_h + (2 + hint_lines);
        // The board on this screen runs to the foot of a 20-row pane.
        let row = CliPlayer::prompt_block_row(19, 20, 1 + reserve);
        let avail = 20usize.saturating_sub(row + 1 + (2 + hint_lines));
        assert!(avail >= 1 + marker_h,
            "a creature row and its marker fit: {avail} rows from row {row}");
        // Which is what the pre-fix budget did not leave: with the block
        // floored at one input row, the board ended at 19 and the list got
        // nothing.
        let unfixed = CliPlayer::prompt_block_row(19, 20, 1 + 1);
        assert_eq!(20usize.saturating_sub(unfixed + 1 + (2 + hint_lines)), 0,
            "the defect: zero rows for the list");
    }

    /// Issue #353: the combat prompts' geometry is a function of the current
    /// terminal width, not of the width the prompt was entered at.
    ///
    /// They used to cache `col`/`mid_w` above the closure that repaints them,
    /// so after a resize the whole block — headings, creature rows, hints and
    /// the row being typed into — was painted at the old column, into the LOG
    /// pane, and stayed there through every redraw. The cached bindings are
    /// gone; what is left to pin is that the column they measure is the one
    /// `render_paged` draws the panel at, at every width.
    #[test]
    fn the_combat_column_is_the_panel_the_frame_draws() {
        for w in [40usize, 60, 70, 80, 99, 100, 120, 200] {
            let col = CliPlayer::middle_panel_col_at(w) as usize;
            assert_eq!(col, w / 5 + 1, "the frame's mid_col at {w}");
            // The panel runs from that column to its right separator, so the
            // column and the width are two halves of one geometry.
            assert_eq!(col + CliPlayer::middle_panel_width_at(w),
                CliPlayer::middle_panel_edge_at(w),
                "column plus width is the panel's edge at {w}");
        }
        // The two sides of the 100-column CARDS-gutter step move together:
        // the column grows and the panel narrows.
        assert_eq!(CliPlayer::middle_panel_col_at(99), 20);
        assert_eq!(CliPlayer::middle_panel_col_at(100), 21);
        assert!(CliPlayer::middle_panel_width_at(100) < CliPlayer::middle_panel_width_at(99));
        // And a resize really does move it, which is the whole defect: a
        // prompt entered at 70 and repainted at 200 must not keep column 15.
        assert_ne!(CliPlayer::middle_panel_col_at(70), CliPlayer::middle_panel_col_at(200));
        assert_eq!(CliPlayer::middle_panel_col_at(70), 15);
        assert_eq!(CliPlayer::middle_panel_col_at(200), 41);
    }

    /// A page is measured in lines, not rows, once rows can wrap (issue
    /// #318): three two-line rows fill a six-line pane, the marker takes a
    /// line when the menu does not fit, and a row taller than the pane is
    /// still shown rather than skipped.
    #[test]
    fn paging_counts_lines_not_rows() {
        let heights = [2usize, 2, 2, 2, 1];
        // Nine lines in a six-line pane: paged, five lines of budget, so two
        // rows fit.
        assert_eq!(CliPlayer::menu_page_lines(&heights, 6, 0, 1), (0, 2, true));
        // From the third row: 2 + 2 + 1 = 5 fits the budget exactly.
        assert_eq!(CliPlayer::menu_page_lines(&heights, 6, 2, 1), (2, 3, true));
        // Everything fits: no marker, no budget lost to it.
        assert_eq!(CliPlayer::menu_page_lines(&heights, 9, 0, 1), (0, 5, false));
        // A row taller than the pane shows anyway.
        assert_eq!(CliPlayer::menu_page_lines(&[7, 1], 3, 0, 1), (0, 1, true));
        // The unit-height case is the old behaviour exactly.
        assert_eq!(CliPlayer::menu_page(30, 10, 0), CliPlayer::menu_page_lines(&[1; 30], 10, 0, 1));
        assert_eq!(CliPlayer::menu_page(30, 10, 27), CliPlayer::menu_page_lines(&[1; 30], 10, 27, 1));
    }

    /// `p` from an uneven page lands on the page that ends just above it,
    /// and from the top on the last page — not on a fixed stride's guess.
    #[test]
    fn the_previous_page_is_exact_with_uneven_rows() {
        let heights = [2usize, 2, 2, 2, 1];
        // From row 2 (the second page), back to row 0.
        assert_eq!(CliPlayer::prev_menu_offset_lines(&heights, 6, 2, 1), 0);
        // From row 4, the budget of 5 holds rows 2 and 3 (2 + 2) — not row 1.
        assert_eq!(CliPlayer::prev_menu_offset_lines(&heights, 6, 4, 1), 2);
        // From the top, the last page: rows 2..5 (2 + 2 + 1 = 5).
        assert_eq!(CliPlayer::prev_menu_offset_lines(&heights, 6, 0, 1), 2);
        // A budget too small for even one row still steps back one row.
        assert_eq!(CliPlayer::prev_menu_offset_lines(&[7, 7, 7], 3, 2, 1), 1);
        assert_eq!(CliPlayer::prev_menu_offset_lines(&[], 6, 0, 1), 0);
    }


    /// Issue #257: an untargeted ability on one of six identically-named
    /// creatures is a different action per creature, and the row's identity
    /// starts with its source.
    #[test]
    fn an_action_is_identified_by_every_object_it_names() {
        use mtg_engine::actions::{Action, Target};
        use mtg_engine::ids::ObjectId;
        let equip = Action::ActivateAbility {
            object_id: ObjectId(7),
            ability_index: 0,
            targets: vec![Target::Object(ObjectId(73))],
            tap_plan: vec![],
            sacrifice: Some(ObjectId(74)),
            x_value: None,
            source_card_id: None,
        };
        assert_eq!(CliPlayer::action_object_ids(&equip), vec![7, 73, 74],
            "source, then targets, then sacrifice");

        let land = Action::PlayLand { object_id: ObjectId(3) };
        assert_eq!(CliPlayer::action_object_ids(&land), vec![3]);

        // Two untapped Islands are the same offer; numbering them is noise.
        let tap = Action::ActivateManaAbility { object_id: ObjectId(3), ability_index: 0 };
        assert!(CliPlayer::action_object_ids(&tap).is_empty());

        // A yes/no or an index names no object at all.
        let yes = Action::ResolveChoice {
            choice: mtg_engine::actions::ResolvedChoice::YesNoDecision(true),
        };
        assert!(CliPlayer::action_object_ids(&yes).is_empty());
    }

    /// Issue #254: a forced target and a forced sacrifice are taken without
    /// asking (CR 601.2c/601.2h), so the row has to say what they are —
    /// otherwise one keypress commits a choice the player was never shown.
    #[test]
    fn a_forced_choice_is_the_one_the_row_names() {
        use mtg_engine::actions::{CastTargetSpec, Target};
        use mtg_engine::ids::{ObjectId, PlayerId};

        // One legal target: forced, so it is named rather than prompted.
        let one = CastTargetSpec::SingleTarget(vec![Target::Player(PlayerId(0))]);
        assert_eq!(CliPlayer::forced_cast_targets(&one), vec![Target::Player(PlayerId(0))]);

        // Two: a chooser runs, and the row promises nothing.
        let two = CastTargetSpec::SingleTarget(vec![
            Target::Player(PlayerId(0)), Target::Player(PlayerId(1))]);
        assert!(CliPlayer::forced_cast_targets(&two).is_empty());

        // A slot the cast asks for is never forced here: the screen it
        // raises is where "one option" is settled, and marking none is a
        // real answer that this must not pre-empt.
        assert!(CliPlayer::forced_cast_targets(&CastTargetSpec::ChosenAtCast).is_empty());

        // Same rule on the cost half.
        assert_eq!(CliPlayer::forced_sacrifice(&[ObjectId(7)]), Some(ObjectId(7)));
        assert_eq!(CliPlayer::forced_sacrifice(&[ObjectId(7), ObjectId(8)]), None);
        assert_eq!(CliPlayer::forced_sacrifice(&[]), None);
    }

    /// And the row actually carries it: "Cast Brimstone Volley targeting
    /// you" is the line that was missing.
    #[test]
    fn a_cast_row_names_the_target_it_will_take_without_asking() {
        use mtg_engine::actions::{CastableSpell, CastTargetSpec, Target};
        use mtg_engine::ids::PlayerId;

        let v = view(Step::PrecombatMain, 5, true);
        let mut cs = CastableSpell {
            object_id: ObjectId(30),
            name: "Brimstone Volley".to_string(),
            is_flashback: false,
            from_graveyard: false,
            target_spec: CastTargetSpec::SingleTarget(vec![Target::Player(PlayerId(0))]),
            tap_plan: vec![],
            exile_x_from_gy_max: None,
            sacrifice_options: vec![],
            additional_cost_label: None,
            alternative_cost: None,
        };
        let row = CliPlayer::cast_row_label(&v, &cs).full();
        assert!(row.contains("targeting you"), "got {row:?}");

        // Two targets: a chooser runs, so the row promises nothing.
        cs.target_spec = CastTargetSpec::SingleTarget(vec![
            Target::Player(PlayerId(0)), Target::Player(PlayerId(1))]);
        let row = CliPlayer::cast_row_label(&v, &cs).full();
        assert!(!row.contains("targeting"), "got {row:?}");

        // A forced sacrifice is named; an unforced one says a choice is coming.
        cs.sacrifice_options = vec![ObjectId(41)];
        cs.additional_cost_label = Some("sacrifice a creature".into());
        let row = CliPlayer::cast_row_label(&v, &cs).full();
        assert!(row.contains("sacrificing"), "got {row:?}");
        cs.sacrifice_options = vec![ObjectId(41), ObjectId(42)];
        let row = CliPlayer::cast_row_label(&v, &cs).full();
        assert!(!row.contains("sacrificing"), "got {row:?}");
        assert!(row.contains("sacrifice a creature"), "got {row:?}");
    }

    /// A `CastableSpell` for one way to cast `name`, paying `alt`, tapping
    /// `taps` copies of object 1.
    pub(crate) fn flashback_of(id: u64, name: &str, alt: mtg_engine::types::ManaCost, taps: usize)
        -> mtg_engine::actions::CastableSpell
    {
        mtg_engine::actions::CastableSpell {
            object_id: ObjectId(id),
            name: name.to_string(),
            is_flashback: true,
            from_graveyard: false,
            target_spec: mtg_engine::actions::CastTargetSpec::NoTargets,
            tap_plan: vec![(ObjectId(1), 0); taps],
            exile_x_from_gy_max: None,
            sacrifice_options: vec![],
            additional_cost_label: None,
            alternative_cost: Some(alt),
        }
    }

    /// Issue #610: CR 113.2c lets one card carry several instances of
    /// flashback at once — Past in Flames grants one equal to the card's mana
    /// cost, alongside the printed one — and CR 601.2b makes which cost to
    /// pay the caster's choice. The engine offers each as its own cast and
    /// keys them on the cost (`invariants/legal.rs`); this menu keyed on
    /// `alternative_cost.is_some()`, one bit for two costs, and both the
    /// `contains` and the `position` lookup then resolved to the first — so
    /// the second cost was dropped from the screen and could not be chosen at
    /// all, while the LLM seat, keyed on the cost since #589, offered both.
    #[test]
    fn two_different_alternative_costs_on_one_object_stay_two_cast_rows() {
        use mtg_engine::types::{Color, ManaCost, ManaSymbol};

        let granted = ManaCost::new(vec![ManaSymbol::Colored(Color::Red)]);
        let printed = ManaCost::new(vec![
            ManaSymbol::Generic(3), ManaSymbol::Colored(Color::Red)]);

        let mut v = view(Step::PrecombatMain, 19, true);
        v.battlefield = vec![creature(1, "Mountain", 0)];

        let mut legal = legal(vec![
            Action::PassPriority,
            Action::CastSpell {
                object_id: ObjectId(30), targets: vec![], sacrifice: None,
                exile_count: None, exile_ids: vec![],
                alternative_cost: Some(granted.clone()),
                tap_plan: vec![(ObjectId(1), 0)],
            },
            Action::CastSpell {
                object_id: ObjectId(30), targets: vec![], sacrifice: None,
                exile_count: None, exile_ids: vec![],
                alternative_cost: Some(printed.clone()),
                tap_plan: vec![(ObjectId(1), 0); 4],
            },
            Action::Concede,
        ]);
        legal.castable_spells = vec![
            flashback_of(30, "Geistflame", granted, 1),
            flashback_of(30, "Geistflame", printed, 4),
        ];

        let (display, labels) = CliPlayer::build_action_menu(&v, &legal);
        let casts: Vec<usize> = display.iter()
            .filter_map(|e| match e { DisplayEntry::Cast(i) => Some(*i), _ => None })
            .collect();
        let rows: Vec<String> = labels.iter().map(MenuLabel::full).collect();
        assert_eq!(casts.len(), 2,
            "both flashback costs are payable and each is its own way to cast              (CR 601.2b), so each is its own row: {rows:#?}");
        assert_eq!(casts, vec![0, 1],
            "and the rows point at the two DIFFERENT castable entries, not              twice at the first: {rows:#?}");
    }

    /// Issue #611: the row's cost note was gated on `!is_flashback`, so a
    /// flashback row never said what it charged and the only thing telling
    /// two flashback costs apart was the tap plan. With the mana already
    /// floating there is no tap plan, both rows render one string, and the
    /// label dedupe two lines below drops the second — so keying the offer on
    /// the cost (#610) is necessary and not sufficient. A row says its cost.
    #[test]
    fn a_flashback_row_says_which_cost_it_charges() {
        use mtg_engine::types::{Color, ManaCost, ManaSymbol};

        let granted = ManaCost::new(vec![ManaSymbol::Colored(Color::Red)]);
        let printed = ManaCost::new(vec![
            ManaSymbol::Generic(3), ManaSymbol::Colored(Color::Red)]);
        let v = view(Step::PrecombatMain, 19, true);

        let row = CliPlayer::cast_row_label(
            &v, &flashback_of(30, "Geistflame", granted.clone(), 0)).full();
        assert!(row.contains("{R}"), "the row names the cost it pays: {row:?}");

        // The whole menu, with the mana floating so neither row has a tap
        // plan left to distinguish it.
        let mut legal = legal(vec![
            Action::PassPriority,
            Action::CastSpell {
                object_id: ObjectId(30), targets: vec![], sacrifice: None,
                exile_count: None, exile_ids: vec![],
                alternative_cost: Some(granted.clone()), tap_plan: vec![],
            },
            Action::CastSpell {
                object_id: ObjectId(30), targets: vec![], sacrifice: None,
                exile_count: None, exile_ids: vec![],
                alternative_cost: Some(printed.clone()), tap_plan: vec![],
            },
            Action::Concede,
        ]);
        legal.castable_spells = vec![
            flashback_of(30, "Geistflame", granted, 0),
            flashback_of(30, "Geistflame", printed, 0),
        ];
        let (display, labels) = CliPlayer::build_action_menu(&v, &legal);
        let rows: Vec<String> = labels.iter().map(MenuLabel::full).collect();
        let casts: Vec<&String> = rows.iter().filter(|r| r.contains("Geistflame")).collect();
        assert_eq!(casts.len(), 2,
            "both costs are payable from the pool, so both are rows: {rows:#?}");
        assert_ne!(casts[0], casts[1],
            "and the two rows are different strings, or the dedupe drops one \
             and the player picks a cost by accident: {rows:#?}");
        assert_eq!(display.iter()
            .filter(|e| matches!(e, DisplayEntry::Cast(_))).count(), 2, "{rows:#?}");
    }

    /// Issue #261: `m` is drawn on any menu taller than the pane, and the
    /// target choosers answered it with "Invalid input 'm'" on the same
    /// frame that offered it — so every option past the first page, the
    /// Cancel row included, was reachable only by typing a number the player
    /// could not see.
    #[test]
    fn m_is_a_control_wherever_the_frame_advertises_it() {
        for rows in [ChooserRows::CancelOnly, ChooserRows::DoneThenCancel] {
            assert_eq!(CliPlayer::parse_target_input("m", 8, rows), TargetInput::NextPage,
                "{rows:?}");
        }
    }

    /// The page arithmetic the marker describes, without a terminal.
    #[test]
    fn a_menu_pages_and_wraps() {
        // Everything fits: one page, no marker.
        assert_eq!(CliPlayer::menu_page(5, 10, 0), (0, 5, false));
        // Too tall: a row is spent on the marker itself.
        assert_eq!(CliPlayer::menu_page(30, 10, 0), (0, 9, true));
        // An offset is always a paged view, even when the rest fits.
        assert_eq!(CliPlayer::menu_page(30, 10, 27), (27, 3, true));
        // An offset past the end clamps rather than underflowing.
        assert_eq!(CliPlayer::menu_page(30, 10, 99), (29, 1, true));
        // A list that fits whole is shown whole whatever the offset: its
        // block reserved no marker row for a page of it (#961).
        assert_eq!(CliPlayer::menu_page(3, 10, 99), (0, 3, false));
        assert_eq!(CliPlayer::menu_page(0, 10, 0), (0, 0, false));

        // `m` walks the pages and comes back to the top.
        let mut off = 0;
        off = CliPlayer::next_menu_offset(off, 9, 30);
        assert_eq!(off, 9);
        off = CliPlayer::next_menu_offset(off, 9, 30);
        assert_eq!(off, 18);
        off = CliPlayer::next_menu_offset(off, 9, 30);
        assert_eq!(off, 27);
        assert_eq!(CliPlayer::next_menu_offset(off, 3, 30), 0, "wraps at the end");
    }

    /// Issue #262: bare Enter used to be a committed answer at the
    /// exile-cost prompt — X=0 for Harvest Pyre, or a silently auto-picked
    /// card for a fixed-count cost. Everywhere else in this CLI the idle key
    /// is the SAFE key (#123), and on the marking screen it stays one: it
    /// confirms what is marked, and an untouched screen has nothing marked.
    #[test]
    fn an_idle_key_at_a_set_prompt_commits_nothing() {
        // Where the count is fixed, an empty confirm fails the count.
        for (min, max) in [(1usize, 1usize), (2, 2), (2, 7)] {
            let msg = CliPlayer::set_count_error(0, min, max);
            assert!(msg.contains("0 marked"), "min={min} max={max}: {msg}");
        }
        // Where an empty answer is legal, the count does not refuse it — so
        // the screen does, until the player says so on purpose.
        assert!(SET_NOTHING_MARKED.contains("n for none"),
            "the way to answer 'none' is named: {SET_NOTHING_MARKED}");
        assert!(matches!(CliPlayer::parse_card_set_input("", 3, false), SetInput::Confirm));
        assert!(matches!(CliPlayer::parse_card_set_input("n", 3, false), SetInput::None),
            "and 'none' is a mark, not a confirm");
    }

    /// A screen with exactly one answer starts on it: Prey Upon with one
    /// creature a side asks two questions of one option each, and typing
    /// them out is busywork. The screen still shows what will be targeted
    /// (#254) — it is Enter that agrees, not silence.
    #[test]
    fn a_set_with_one_answer_starts_marked() {
        assert!(CliPlayer::set_is_forced(1, 1, 1), "one row, one required");
        assert!(CliPlayer::set_is_forced(3, 3, 3), "Skaab Ruinator exiling its whole graveyard");
        // A real choice is never pre-made.
        assert!(!CliPlayer::set_is_forced(0, 1, 1),
            "'up to one' with one option can still be answered with none");
        assert!(!CliPlayer::set_is_forced(0, 2, 2), "nor can 'up to two'");
        assert!(!CliPlayer::set_is_forced(1, 1, 3), "one of three is a choice");
        assert!(!CliPlayer::set_is_forced(2, 2, 5), "two of five is a choice");
        assert!(!CliPlayer::set_is_forced(0, 0, 0), "an empty screen decides nothing");
    }

    /// Issue #325: the ordering prompt reads one line — the indices in
    /// order, in any spacing, commas allowed — and refuses anything that is
    /// not every index exactly once, saying which. Enter alone keeps the
    /// order shown; the pane keys and pagers are the usual letters.
    #[test]
    fn an_ordering_is_every_index_exactly_once() {
        assert_eq!(CliPlayer::parse_order_input("2 0 1", 3), OrderInput::Order(vec![2, 0, 1]));
        assert_eq!(CliPlayer::parse_order_input(" 2,0, 1 ", 3), OrderInput::Order(vec![2, 0, 1]));
        assert_eq!(CliPlayer::parse_order_input("", 3), OrderInput::Order(vec![0, 1, 2]),
            "Enter keeps the order shown");
        assert_eq!(CliPlayer::parse_order_input("s", 3), OrderInput::Pane('s'));
        assert_eq!(CliPlayer::parse_order_input("i", 3), OrderInput::Pane('i'));
        assert_eq!(CliPlayer::parse_order_input("m", 3), OrderInput::NextPage);
        assert_eq!(CliPlayer::parse_order_input("p", 3), OrderInput::PrevPage);
        for (input, why) in [
            ("0 1", "missing 2"), ("0 1 1", "listed twice"), ("0 1 3", "out of range"),
            ("0 x 1", "not a number"), ("0 1 2 2", "listed twice"),
        ] {
            match CliPlayer::parse_order_input(input, 3) {
                OrderInput::Invalid(msg) => assert!(msg.contains(why), "{input:?}: {msg}"),
                other => panic!("{input:?} was accepted as {other:?}"),
            }
        }
    }

    /// Issue #676: `concede` is one word at every screen — exactly that word,
    /// in any case — and a confirmed one replaces the screen's answer rather
    /// than following it: whatever the screen was about to return is never
    /// returned, so a concede at the mulligan keeps no hand first.
    #[test]
    fn concede_replaces_the_screens_answer_at_any_prompt() {
        for word in ["concede", "  Concede ", "CONCEDE"] {
            assert!(super::is_concede_word(word), "{word:?}");
        }
        for not in ["c", "conc", "concede now", "0", ""] {
            assert!(!super::is_concede_word(not), "{not:?}");
        }
        let conceded = super::answer_or_concede(|| {
            std::panic::resume_unwind(Box::new(super::ConcedeRequested));
        });
        assert!(matches!(conceded, Action::Concede));
        let answered = super::answer_or_concede(|| Action::MulliganKeep);
        assert!(matches!(answered, Action::MulliganKeep), "a screen that was answered is untouched");
        let other = std::panic::catch_unwind(|| super::answer_or_concede(|| panic!("a real bug")));
        assert!(other.is_err(), "any other panic still propagates");
    }

    /// The word is advertised where every screen's keys are (#676).
    #[test]
    fn every_hint_line_names_the_concede_word() {
        assert!(super::viewer_hints('p').contains("[concede]"));
        assert!(super::viewer_hints('b').contains("[concede]"));
        assert!(super::SET_HOW_TO.contains("[concede]"));
        assert!(super::ORDER_HOW_TO.contains("[concede]"));
        assert!(CliPlayer::x_funding_hint(3, false).contains("concede"));
    }

    /// Issue #715: the card browser (searches, looks, Nevermore's naming)
    /// reads keys into a filter, so the word reaches it as a filter; its
    /// footer names the word in every state, and says what Enter does once
    /// the word is typed.
    #[test]
    fn the_card_browser_footer_names_the_concede_word() {
        for decline in [false, true] {
            for (filter, empty) in [("", false), ("isl", false), ("zzz", true), ("", true)] {
                let footer = CliPlayer::card_browser_footer(filter, decline, empty);
                assert!(footer.contains("concede"), "{filter:?} {decline} {empty}: {footer}");
            }
            for typed in ["concede", "Concede"] {
                let footer = CliPlayer::card_browser_footer(typed, decline, true);
                assert!(footer.starts_with("Enter = concede"), "{footer}");
            }
        }
    }

    /// Issue #637: the combat damage division reads one number in range;
    /// Enter alone is the amount the hint names; the pane keys work; and
    /// a refusal says which bound was crossed.
    #[test]
    fn a_damage_amount_is_one_number_in_range() {
        assert_eq!(CliPlayer::parse_amount_input("4", 2, 5, 2), AmountInput::Amount(4));
        assert_eq!(CliPlayer::parse_amount_input(" 5 ", 2, 5, 2), AmountInput::Amount(5));
        assert_eq!(CliPlayer::parse_amount_input("", 2, 5, 2), AmountInput::Amount(2), "Enter is lethal");
        assert_eq!(CliPlayer::parse_amount_input("0", 0, 5, 2), AmountInput::Amount(0),
            "none of it is an amount too (CR 510.1c)");
        assert_eq!(CliPlayer::parse_amount_input("", 0, 5, 2), AmountInput::Amount(2));
        assert_eq!(CliPlayer::parse_amount_input("", 0, 3, 5), AmountInput::Amount(3), "all there is, short of lethal");
        assert_eq!(CliPlayer::parse_amount_input("", 2, 5, 0), AmountInput::Amount(2), "a prompt from an older save");
        assert_eq!(CliPlayer::parse_amount_input("i", 2, 5, 2), AmountInput::Pane('i'));
        for (input, why) in [("1", "less than lethal"), ("6", "more than is left"), ("x", "not a number"),
                             ("-1", "not a number")] {
            match CliPlayer::parse_amount_input(input, 2, 5, 2) {
                AmountInput::Invalid(msg) => assert!(msg.contains(why), "{input:?}: {msg}"),
                other => panic!("{input:?} was accepted as {other:?}"),
            }
        }
    }

    /// The amount typed is not the option's place in the list: a trampler's
    /// last blocker is asked about from what is lethal to it (CR 702.19b),
    /// so the first option there is that many.
    #[test]
    fn an_amount_is_the_option_that_many_past_the_least() {
        let options: Vec<String> = (2..=5).map(|a| format!("{a} to Bear")).collect();
        for (amount, index) in [(2, 0), (4, 2), (5, 3)] {
            match CliPlayer::amount_choice(amount, 2, &options) {
                Action::ResolveChoice { choice: mtg_engine::actions::ResolvedChoice::ChosenIndex(i, label) } =>
                    assert_eq!((i, label), (index, format!("{amount} to Bear"))),
                other => panic!("{amount}: {other:?}"),
            }
        }
    }

    /// What Enter alone assigns is said beside the range: lethal, or all
    /// that is left where lethal is more than that (CR 510.1c asks for no
    /// lethal minimum). A prompt from a save older than its `lethal` had
    /// lethal as its least.
    #[test]
    fn the_amount_hint_says_what_enter_assigns() {
        assert_eq!(CliPlayer::amount_hint(0, 5, 2), "  Amount 0-5 (Enter = 2, lethal; or concede)> ");
        assert_eq!(CliPlayer::amount_hint(0, 3, 5), "  Amount 0-3 (Enter = 3, all that is left; or concede)> ");
        assert_eq!(CliPlayer::amount_hint(2, 5, 2), "  Amount 2-5 (Enter = 2, lethal; or concede)> ");
        assert_eq!(CliPlayer::amount_hint(2, 5, 0), "  Amount 2-5 (Enter = 2, lethal; or concede)> ");
    }

    /// A row of the ordering screen says whose trigger it is (by id and P/T),
    /// what it does, and what set it off; without the engine's details it is
    /// the option text.
    #[test]
    fn an_ordering_row_says_whose_what_and_why() {
        use mtg_engine::state::TriggerOrderOption;
        let v = view(Step::PrecombatMain, 8, true);
        let details = vec![TriggerOrderOption {
            source: ObjectId(34), source_name: "Unruly Mob".into(), power_toughness: Some((1, 1)),
            kind: "triggered ability".into(), ability: "put a +1/+1 counter on Unruly Mob".into(),
            cause: "Unruly Mob (#23) died".into(),
        }];
        let options = vec!["Unruly Mob's triggered ability (put a +1/+1 counter on Unruly Mob) [source 1/1, #34]".to_string()];
        let rows = CliPlayer::ordering_rows(&v, &OrderingPrompt {
            description: "d", options: &options, details: &details });
        assert_eq!(rows, vec![vec![
            "Unruly Mob (#34) 1/1 — triggered ability: put a +1/+1 counter on Unruly Mob".to_string(),
            "triggered by: Unruly Mob (#23) died".to_string(),
        ]]);
        let bare = CliPlayer::ordering_rows(&v, &OrderingPrompt {
            description: "d", options: &options, details: &[] });
        assert_eq!(bare, vec![vec![options[0].clone()]]);

        // Two of one ability of one source, each about another Vampire (CR
        // 603.3b): what set each off is what tells the rows apart.
        let heir = |id: u32| TriggerOrderOption {
            source: ObjectId(2), source_name: "Rakish Heir".into(), power_toughness: Some((2, 2)),
            kind: "triggered ability".into(), ability: "put a +1/+1 counter on that Vampire".into(),
            cause: format!("Vampire Interloper (#{id}) dealt 2 combat damage to p1"),
        };
        let options = vec!["Rakish Heir's triggered ability".to_string(); 2];
        let rows = CliPlayer::ordering_rows(&v, &OrderingPrompt {
            description: "d", options: &options, details: &[heir(5), heir(6)] });
        assert_eq!(rows[0][0], rows[1][0]);
        assert_eq!([&rows[0][1], &rows[1][1]], [5, 6].map(|id|
            format!("triggered by: Vampire Interloper (#{id}) dealt 2 combat damage to p1")).each_ref());
    }

    /// Issue #558: the "Sources:" block exists because "all their info"
    /// includes what the card says, and a source that has already died is on
    /// no pane. It found the card by name, `source_name` is the name of the
    /// face that is UP, and a card is named by its front face (CR 712.6a) —
    /// so for a transformed permanent the lookup missed, the `continue`
    /// fired, and the whole block including its heading was dropped with
    /// nothing on the screen saying so. Every transforming card in the set
    /// was affected.
    ///
    /// The second half is the face: a back-face name resolved to the card
    /// would print the FRONT face's cost, type line and text, which trades a
    /// silence for a false card. So the assertion is about Merciless
    /// Predator's own text, not merely about the block being non-empty.
    #[test]
    fn the_ordering_screen_finds_the_text_of_a_transformed_source() {
        use mtg_engine::state::TriggerOrderOption;
        let detail = |name: &str, id: u64| TriggerOrderOption {
            source: ObjectId(id), source_name: name.into(), power_toughness: Some((3, 2)),
            kind: "upkeep trigger".into(),
            ability: "transform back if 2+ spells cast".into(),
            cause: "the upkeep step began".into(),
        };
        let options = vec![String::new(), String::new()];

        let details = vec![detail("Merciless Predator", 27), detail("Reckless Waif", 28)];
        let sources = CliPlayer::ordering_sources(&OrderingPrompt {
            description: "d",
            options: &options, details: &details });

        assert_eq!(sources.len(), 2, "both faces are sources with text: {sources:?}");
        let (back_head, back_text) = &sources[0];
        assert!(back_head.starts_with("Merciless Predator"),
            "the block is headed by the face that is up: {back_head}");
        assert!(back_head.contains("3/2"),
            "and carries that face's P/T, not the front face's 1/1: {back_head}");
        assert!(back_text.iter().any(|l| l.contains("transform")),
            "and that face's text: {back_text:?}");

        let (front_head, _) = &sources[1];
        assert!(front_head.starts_with("Reckless Waif"),
            "the front face still resolves to itself: {front_head}");
        assert_ne!(back_head, front_head,
            "the two faces of one card are two different blocks");
    }

    /// A source the registry cannot place says so rather than vanishing.
    /// The silence was the worse half of #558: a reader cannot tell a screen
    /// whose sources have no text from one that chose to print none.
    #[test]
    fn an_unplaceable_ordering_source_is_named_rather_than_dropped() {
        use mtg_engine::state::TriggerOrderOption;
        let details = vec![TriggerOrderOption {
            source: ObjectId(9), source_name: "Not A Card At All".into(),
            power_toughness: None, kind: "dies trigger".into(),
            ability: String::new(), cause: "it died".into(),
        }];
        let options = vec![String::new()];
        let sources = CliPlayer::ordering_sources(&OrderingPrompt {
            description: "d",
            options: &options, details: &details });

        assert_eq!(sources.len(), 1, "the source is still listed: {sources:?}");
        assert!(sources[0].0.contains("Not A Card At All"), "by name: {sources:?}");
    }

    /// The ordering screen's body pages when it is taller than the terminal,
    /// keeping a line for the marker, and `m`/`p` walk the pages and wrap.
    #[test]
    fn the_ordering_screen_pages_its_body() {
        let one = BodyPage::new(5, 10, 0);
        assert!(!one.paged);
        assert_eq!((one.start, one.end), (0, 5));
        let first = BodyPage::new(20, 6, 0);
        assert!(first.paged);
        assert_eq!((first.start, first.end), (0, 5), "five lines, one for the marker");
        let second = BodyPage::new(20, 6, first.next_offset());
        assert_eq!((second.start, second.end), (5, 10));
        let last = BodyPage::new(20, 6, BodyPage::new(20, 6, 0).prev_offset());
        assert_eq!((last.start, last.end), (15, 20), "p from the top is the last page");
        assert_eq!(last.next_offset(), 0, "m from the last page wraps to the top");
        assert_eq!(second.prev_offset(), 0);
    }

    /// Issue #468: a live regeneration shield (CR 701.19a) is public
    /// information — it decides whether removal is worth casting and whether
    /// a block trades — and nothing on the interactive surface read it. The
    /// row carried `[T]`, `[S]`, `(2d)` and the aura list and not this, so
    /// the only trace of a shield was the line that spent it.
    #[test]
    fn a_live_regeneration_shield_is_on_the_row_and_in_the_inspector() {
        let mut corpse = creature(58, "Walking Corpse", 0);

        let (_, _, flags) = CliPlayer::creature_row_parts(&corpse, None);
        assert!(!flags.contains("[R"), "no shield, no mark; got {flags}");
        assert!(!CliPlayer::inspect_row(&corpse, 7, PlayerId(0)).contains("[R"));

        corpse.regeneration_shields = 1;
        let (_, _, flags) = CliPlayer::creature_row_parts(&corpse, None);
        assert!(flags.contains(" [R]"), "got {flags}");
        let row = CliPlayer::inspect_row(&corpse, 7, PlayerId(0));
        assert!(row.contains(" [R]"), "the inspector says it too; got {row}");

        // A second shield stacks (CR 701.19a is per-destruction), so the
        // count is what a player needs, not the fact.
        corpse.regeneration_shields = 2;
        let (_, _, flags) = CliPlayer::creature_row_parts(&corpse, None);
        assert!(flags.contains(" [Rx2]"), "got {flags}");
        let row = CliPlayer::inspect_row(&corpse, 7, PlayerId(0));
        assert!(row.contains(" [Rx2]"), "got {row}");
    }

    /// Issue #503: the bracket used to be the bare names comma-joined, so
    /// `[Spectral Flight,Silver-Inlaid Dagger]` on one creature was an Aura
    /// and an Equipment, controlled by two different players, rendered
    /// identically. Both facts decide play (CR 704.5m vs 704.5n: the Aura
    /// falls to its owner's graveyard, the Equipment merely unattaches) and
    /// both were on the `i` screen all along.
    #[test]
    fn the_attachment_bracket_says_which_it_is_and_whose() {
        let you = PlayerId(0);
        let mut traveler = creature(37, "Doomed Traveler", 1);
        traveler.attached_to = None;

        let mut flight = creature(22, "Spectral Flight", 0);
        flight.card_types = vec![CardType::Enchantment];
        flight.attached_to = Some(ObjectId(37));
        let mut dagger = creature(41, "Silver-Inlaid Dagger", 1);
        dagger.card_types = vec![CardType::Artifact];
        dagger.subtypes = vec!["Equipment".into()];
        dagger.attached_to = Some(ObjectId(37));

        let all = vec![traveler.clone(), flight.clone(), dagger.clone()];
        let marks = CliPlayer::attachment_marks(ObjectId(37), &all, you);
        assert_eq!(marks,
            " [aura Spectral Flight (yours)] [equip Silver-Inlaid Dagger]",
            "the Aura is the viewer's on the opponent's creature, so it is \
             marked; the Equipment is the host's controller's, so it is not");

        // Seen from the other seat the same board reads the other way round.
        let marks = CliPlayer::attachment_marks(ObjectId(37), &all, PlayerId(1));
        assert_eq!(marks,
            " [aura Spectral Flight (opp)] [equip Silver-Inlaid Dagger]");

        // CR 301.5d: an Equipment stays attached across a control change, so
        // a stolen creature carries its former controller's Equipment into
        // the thief's half of the pane. This is the case the bare bracket was
        // actively misleading about.
        let mut stolen = all.clone();
        stolen[0].controller = you;
        let marks = CliPlayer::attachment_marks(ObjectId(37), &stolen, you);
        assert_eq!(marks,
            " [aura Spectral Flight] [equip Silver-Inlaid Dagger (opp)]");

        // Two of a kind is one entry with a count — the pane is at its width
        // budget and saying one thing twice is what it cannot afford.
        let mut doubled = all.clone();
        let mut second = flight.clone();
        second.object_id = ObjectId(23);
        doubled.push(second);
        let marks = CliPlayer::attachment_marks(ObjectId(37), &doubled, you);
        assert_eq!(marks,
            " [aura 2x Spectral Flight (yours)] [equip Silver-Inlaid Dagger]");

        // And a creature with nothing on it says nothing.
        assert_eq!(CliPlayer::attachment_marks(ObjectId(99), &all, you), "");
    }

    /// Issue #333: nothing on the battlefield said a permanent was a

    /// legend, so the legend rule (CR 704.5j) fired with no warning. A
    /// legendary creature's row carries "legendary" ahead of its keywords;
    /// a non-creature legend gets the word after its name.
    #[test]
    fn a_legends_battlefield_row_says_so() {
        let mut mikaeus = creature(24, "Mikaeus, the Lunarch", 0);
        mikaeus.supertypes = vec![mtg_engine::types::Supertype::Legendary];
        mikaeus.keywords = vec![mtg_engine::types::Keyword::Flying];
        let (head, elastic, _flags) = CliPlayer::creature_row_parts(&mikaeus, None);
        assert_eq!(head, "Mikaeus, the Lunarch 2/2");
        assert_eq!(elastic, " (legendary, flying)");

        let plain = creature(25, "Grizzly Bears", 0);
        let (_, elastic, _) = CliPlayer::creature_row_parts(&plain, None);
        assert_eq!(elastic, "", "a non-legend says nothing about it");

        let mut grimoire = creature(26, "Grimoire of the Dead", 0);
        grimoire.card_types = vec![CardType::Artifact];
        grimoire.supertypes = vec![mtg_engine::types::Supertype::Legendary];
        assert_eq!(CliPlayer::legend_mark(&grimoire), " (legendary)");
        assert_eq!(CliPlayer::legend_mark(&plain), "");
    }

    /// Issue #322: a key the line reader does not bind — Tab, an arrow,

    /// Home, a function key — used to be dropped, and dropping it
    /// concatenated the digits typed either side of it: `0 <Tab> 1` was the
    /// buffer `01`, accepted as option 1, at a prompt where `0 1` is refused.
    /// Such a key now separates what is typed around it, so the same
    /// keystrokes read `0 1` and get the same refusal.
    #[test]
    fn an_unbound_key_between_two_digits_keeps_them_apart() {
        let none = KeyModifiers::NONE;
        for (name, code) in [
            ("Tab", KeyCode::Tab), ("BackTab", KeyCode::BackTab),
            ("Left", KeyCode::Left), ("Right", KeyCode::Right),
            ("Home", KeyCode::Home), ("End", KeyCode::End),
            ("Delete", KeyCode::Delete), ("Insert", KeyCode::Insert),
            ("F1", KeyCode::F(1)), ("Esc", KeyCode::Esc),
            ("Up", KeyCode::Up), ("PageDown", KeyCode::PageDown),
        ] {
            let mut buf = String::new();
            edit_line(&mut buf, KeyCode::Char('0'), none);
            let changed = edit_line(&mut buf, code, none);
            edit_line(&mut buf, KeyCode::Char('1'), none);
            assert_eq!(buf, "0 1", "{name} between two digits");
            assert!(changed, "{name} is painted, not swallowed");
        }
    }

    /// Issue #51 still holds: an unbound chord is never typed as its
    /// character. Ctrl-L is not the `l` shortcut, and crossterm's report of
    /// Ctrl-\ as the digit `4` with CONTROL set does not pick option 4. Those
    /// chords separate like any other unbound key.
    #[test]
    fn an_unbound_chord_is_a_separator_and_never_its_character() {
        let mut buf = String::from("1");
        edit_line(&mut buf, KeyCode::Char('l'), KeyModifiers::CONTROL);
        assert_eq!(buf, "1 ");
        edit_line(&mut buf, KeyCode::Char('4'), KeyModifiers::CONTROL);
        assert_eq!(buf, "1 ", "a second separator in a row adds nothing");
        edit_line(&mut buf, KeyCode::Char('x'), KeyModifiers::ALT);
        assert_eq!(buf, "1 ");
        assert!(!buf.contains('l') && !buf.contains('4') && !buf.contains('x'));
    }

    /// A separator pressed before anything is typed, or after the number,
    /// changes nothing the reader will see: the line is read trimmed, so
    /// `<Tab> 0 <Tab> <Enter>` is still the answer `0`. A separator is only
    /// ever inserted BETWEEN characters.
    #[test]
    fn a_separator_at_either_end_is_not_kept() {
        let none = KeyModifiers::NONE;
        let mut buf = String::new();
        assert!(!edit_line(&mut buf, KeyCode::Tab, none), "nothing to separate yet");
        assert_eq!(buf, "");
        edit_line(&mut buf, KeyCode::Char('0'), none);
        edit_line(&mut buf, KeyCode::Tab, none);
        assert_eq!(buf.trim(), "0");
    }

    /// The editing keys keep their meaning through the shared helper:
    /// Backspace takes one character (a separator included), Ctrl-U kills
    /// the line (#79), and the return value says whether there is anything
    /// new to paint.
    #[test]
    fn editing_keys_still_edit() {
        let none = KeyModifiers::NONE;
        let mut buf = String::new();
        assert!(!edit_line(&mut buf, KeyCode::Backspace, none), "nothing to erase");
        assert!(edit_line(&mut buf, KeyCode::Char('1'), none));
        assert!(edit_line(&mut buf, KeyCode::Char('2'), none));
        assert!(edit_line(&mut buf, KeyCode::Tab, none));
        assert_eq!(buf, "12 ");
        assert!(edit_line(&mut buf, KeyCode::Backspace, none));
        assert_eq!(buf, "12", "Backspace erases the separator like any character");
        assert!(edit_line(&mut buf, KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(buf, "");
        assert!(!edit_line(&mut buf, KeyCode::Char('u'), KeyModifiers::CONTROL),
            "an already-empty line has nothing to repaint");
    }

    /// The prompt row is drawn inside the middle panel, so it has the
    /// panel's width and not the terminal's. Three hints read 50, 60 and 61

    /// Issue #320: the prompt line has to fit what it is drawn in. The
    /// exile cost used to be asked inside the middle panel, where the hint
    /// plus room to type had to fit 58 columns; it is asked on its own
    /// screen now, whose how-to wraps to the terminal instead of running
    /// off it.
    #[test]
    fn the_set_screens_how_to_wraps_to_its_screen() {
        for width in [58usize, 80, 100, 200] {
            let lines = CliPlayer::wrap_indented(SET_HOW_TO, width);
            assert!(lines.iter().all(|l| str_cols(l) <= width),
                "at {width}: {lines:?}");
            assert_eq!(lines.concat().split_whitespace().collect::<Vec<_>>(),
                SET_HOW_TO.split_whitespace().collect::<Vec<_>>(),
                "and every key survives at {width}");
        }
    }

    /// The bound the prompt reader uses is the panel's, not the terminal's.
    /// They differ by the right gutter plus the borders — 22 columns at 100
    /// — and reading the wrong one is the whole of #320.
    #[test]
    fn the_prompt_bound_is_the_panel_not_the_terminal() {
        // Wherever a CARDS pane exists, the panel's border is strictly
        // inside the terminal, so a prompt that stopped at the terminal's
        // edge had already crossed the border and eaten into that pane.
        for w in [100usize, 120, 160, 200] {
            assert!(CliPlayer::middle_panel_edge_at(w) < w,
                "at {w} columns the panel border is inside the terminal");
        }
        // 100 exactly: 20-column gutters, a 58-column middle panel, its
        // right border in column 79 — 21 columns short of the terminal's.
        assert_eq!(CliPlayer::middle_panel_edge_at(100), 79);
        // Below 100 there is no right pane, and the panel does run to the
        // edge; the bound is then the same one and still correct.
        assert_eq!(CliPlayer::middle_panel_edge_at(80), 80);
    }

    /// What an echo is allowed to print, stated as an invariant rather than as
    /// three copies of the arithmetic: whatever column a reader starts at, the
    /// last column it may paint is inside the panel's right border.
    ///
    /// The border is also what it may *erase* — `repaint_input_line` blanks
    /// exactly the columns it paints — so a cap that overshoots takes the
    /// frame and the CARDS pane's content with it, which is #591.
    #[test]
    fn an_echo_never_reaches_past_the_panel_border() {
        for w in [80usize, 100, 120, 150, 200] {
            let edge = CliPlayer::middle_panel_edge_at(w);
            let content = CliPlayer::middle_panel_col_at(w);
            for col in [content, content + 4, content + 40] {
                let cap = CliPlayer::echo_cap_at(w, col);
                assert!(usize::from(col) + cap <= edge,
                    "at {w} columns, an echo from column {col} may paint {cap} \
                     columns, which reaches {} — past the border at {edge}",
                    usize::from(col) + cap);
            }
            // And the bound really is tighter than the terminal's wherever a
            // CARDS pane exists: this is the difference the dialog was missing.
            if w >= 100 {
                let col = content;
                assert!(CliPlayer::echo_cap_at(w, col)
                        < w.saturating_sub(usize::from(col) + 1),
                    "at {w} columns the panel bound is strictly inside the terminal's");
            }
            // A prompt whose text has already filled the panel gets no echo
            // rather than an underflowed one.
            assert_eq!(CliPlayer::echo_cap_at(w, u16::MAX), 0);
        }
    }

    /// Every reader that echoes what is typed takes its cap from the one
    /// function that knows where the border is.
    ///
    /// `confirm_yn` was the exception and nothing said so: it measured against
    /// `terminal::size`, the other two against the panel, and the three
    /// computations sat 70 lines apart with no way to see them disagree
    /// (#591 — the y/n dialog printed 27 columns past the frame at 150). The
    /// arithmetic being right in `echo_cap_at` is checked above; this checks
    /// that it is the arithmetic each reader actually uses, which is the half
    /// that was wrong.
    #[test]
    fn every_prompt_echo_takes_its_cap_from_the_panel_not_the_terminal() {
        let src = include_str!("cli.rs");
        let caps: Vec<&str> = src.lines()
            .map(str::trim)
            .filter(|l| l.starts_with("let echo_cap")
                || l.starts_with("let mut echo_cap")
                || l.starts_with("echo_cap ="))
            .collect();
        // Three readers, each binding a cap and re-deriving it on a resize.
        assert!(caps.len() >= 6,
            "expected every reader's cap to be found; got {caps:#?}");
        for line in &caps {
            assert!(line.contains("echo_cap_at"),
                "an echo cap computed some other way is a cap that can disagree \
                 with the panel's border: {line:?}");
        }
    }

    /// The escape and the deliberate empty selection are different keys, and
    /// the empty one is still refused when the cost demands a card.
    #[test]
    fn a_set_prompt_has_a_cancel_and_a_none() {
        // An additional cost can be backed out of; a turn-based action
        // cannot, and there `c` is just a word.
        for word in ["c", "cancel"] {
            assert!(matches!(CliPlayer::parse_card_set_input(word, 3, true), SetInput::Cancel));
            assert!(matches!(CliPlayer::parse_card_set_input(word, 3, false), SetInput::Invalid(_)));
        }
        // Harvest Pyre for X=0: "none" is a mark of its own, so the empty
        // answer is chosen rather than fallen into.
        assert!(matches!(CliPlayer::parse_card_set_input("n", 3, true), SetInput::None));
        assert!(matches!(CliPlayer::parse_card_set_input("none", 3, true), SetInput::None));
        // A fixed-count cost cannot be answered with nothing.
        assert!(CliPlayer::set_count_error(0, 1, 1).contains("exactly 1"));
    }

    /// A target slot with a target already named in front of it says which
    /// one, because that is what decides the rows.
    #[test]
    fn a_target_set_question_names_what_is_already_targeted() {
        // The heading names the action, like every other marking screen,
        // and never carries the question.
        assert_eq!(CliPlayer::target_set_title("Feeling of Dread: choose up to 2 targets"),
            "CHOOSE TARGETS FOR FEELING OF DREAD");
        assert_eq!(CliPlayer::target_set_title("Memory's Journey"),
            "CHOOSE TARGETS FOR MEMORY'S JOURNEY");
        // Every marking screen heads itself the same way, off the source the
        // engine names — and never carries the question with it.
        assert_eq!(
            CliPlayer::prompt_source_name(
                "Curse of Oblivion: choose 2 cards to exile from your graveyard"),
            "CURSE OF OBLIVION");
        // A bare "up to N": nothing in front, so nothing to say.
        assert_eq!(CliPlayer::target_set_question(&[], 0, 2, 4),
            "Mark up to 2 of the 4 targets below.");
        // Memory's Journey: the player was named first, and the cards are
        // from that player's graveyard.
        assert_eq!(CliPlayer::target_set_question(&["Opponent".into()], 0, 3, 5),
            "Targeting Opponent. Mark up to 3 of the 5 targets below.");
        assert_eq!(CliPlayer::target_set_question(&["You".into(), "Grizzly Bears".into()], 1, 1, 2),
            "Targeting You, Grizzly Bears. Mark 1 of the 2 targets below.");
    }

    /// The refusals a set screen gives, and what each is about.
    #[test]
    fn a_set_prompt_says_why_it_refused() {
        match CliPlayer::parse_card_set_input("x", 3, false) {
            SetInput::Invalid(why) => assert!(why.contains("not a number"), "{why}"),
            other => panic!("got {other:?}"),
        }
        match CliPlayer::parse_card_set_input("5", 3, false) {
            SetInput::Invalid(why) => assert!(why.contains("numbered 0-2"), "{why}"),
            other => panic!("got {other:?}"),
        }
        assert_eq!(CliPlayer::set_count_error(1, 2, 2), "1 marked — mark exactly 2 cards");
        assert_eq!(CliPlayer::set_count_error(4, 0, 3), "4 marked — mark at most 3 cards");
        assert_eq!(CliPlayer::set_count_error(1, 2, 5), "1 marked — mark between 2 and 5 cards");
        // #1020: a combat refusal wider than the pane is wrapped onto the
        // row under it, or, given one row, shortened with its instruction
        // kept: a bare clip ended the menace refusal at "— add".
        let menace = "Terror of Kruin Pass 4/3 (opp) can't be blocked by fewer than 2 creatures (CR 509.1b) \
— add blockers or drop the block.";
        let two = CliPlayer::notice_rows(menace, 94, 2);
        assert!(two.len() == 2 && two.iter().all(|l| str_cols(l) <= 94) && two[1].ends_with("drop the block."), "{two:?}");
        for w in [94, 70, 63] {
            let one = CliPlayer::notice_rows(menace, w, 1);
            assert!(one.len() == 1 && str_cols(&one[0]) <= w && one[0].ends_with("— add blockers or drop the block."),
                "{one:?} in {w}");
        }
        assert_eq!(CliPlayer::notice_rows("short", 94, 1), vec!["short".to_string()]);
        // Wrapped rows keep the indent, and a wide-character input is
        // measured in columns, not characters.
        let indented = CliPlayer::notice_rows(&format!("  {menace}"), 94, 2);
        assert!(indented.iter().all(|l| l.starts_with("  ") && str_cols(l) <= 94), "{indented:?}");
        let wide = CliPlayer::notice_rows("'\u{4e00}\u{4e00}\u{4e00}\u{4e00}\u{4e00}\u{4e00}' is not a number — type a number", 20, 2);
        assert!(wide.iter().all(|l| str_cols(l) <= 20), "{wide:?}");
        // #1016: `a`'s refusal says the count the screen takes, as the
        // heading and Confirm do: "exactly" on a discard or mulligan bottom.
        assert_eq!(CliPlayer::all_refused(10, 3, 3), "a marks all 10 — this takes exactly 3; mark the ones you want");
        assert_eq!(CliPlayer::all_refused(7, 1, 1), "a marks all 7 — this takes exactly 1; mark the ones you want");
        assert_eq!(CliPlayer::all_refused(8, 0, 2), "a marks all 8 — this takes at most 2; mark the ones you want");
        assert_eq!(CliPlayer::all_refused(8, 1, 3), "a marks all 8 — this takes between 1 and 3; mark the ones you want");
    }

    /// Issue #288: a bare Enter meant three different things at the three
    /// target choosers — `prompt_target` cancelled, and both "up to N"
    /// prompts CAST. Enter is the reversible key everywhere else in this
    /// CLI (#123), so it cancels at every chooser; stopping early keeps its
    /// own row and its own word.
    #[test]
    fn enter_abandons_the_cast_at_every_target_chooser() {
        for rows in [ChooserRows::CancelOnly, ChooserRows::DoneThenCancel] {
            assert_eq!(CliPlayer::parse_target_input("", 3, rows), TargetInput::Cancel,
                "{rows:?}");
            assert_eq!(CliPlayer::parse_target_input("   ", 3, rows), TargetInput::Cancel,
                "{rows:?}");
            assert_eq!(CliPlayer::parse_target_input("c", 3, rows), TargetInput::Cancel);
            assert_eq!(CliPlayer::parse_target_input("CANCEL", 3, rows), TargetInput::Cancel);
        }
        // Stopping early is still reachable — by its row and by its word.
        assert_eq!(CliPlayer::parse_target_input("3", 3, ChooserRows::DoneThenCancel),
            TargetInput::Done);
        assert_eq!(CliPlayer::parse_target_input("done", 3, ChooserRows::DoneThenCancel),
            TargetInput::Done);
        assert_eq!(CliPlayer::parse_target_input("4", 3, ChooserRows::DoneThenCancel),
            TargetInput::Cancel);
        // ...and is not offered where there is nothing to stop collecting.
        assert_eq!(CliPlayer::parse_target_input("3", 3, ChooserRows::CancelOnly),
            TargetInput::Cancel);
        assert_eq!(CliPlayer::parse_target_input("done", 3, ChooserRows::CancelOnly),
            TargetInput::Invalid);
    }

    /// The targets themselves, the info panes, and everything else.
    #[test]
    fn a_target_chooser_reads_indices_panes_and_nothing_else() {
        let rows = ChooserRows::DoneThenCancel;
        assert_eq!(CliPlayer::parse_target_input("0", 3, rows), TargetInput::Pick(0));
        assert_eq!(CliPlayer::parse_target_input("2", 3, rows), TargetInput::Pick(2));
        for k in ['l', 'g', 'e', 'd', 'i', '/'] {
            assert_eq!(CliPlayer::parse_target_input(&k.to_string(), 3, rows),
                TargetInput::Panel(k));
        }
        for bad in ["x", "-1", "99", "0 1", "back", "escape"] {
            assert_eq!(CliPlayer::parse_target_input(bad, 3, rows), TargetInput::Invalid,
                "{bad}");
        }
    }

    /// Issue #366: the hint line under a prompt is the only documentation
    /// the side viewers have, so what it lists and what the reader accepts
    /// have to be the same set.
    ///
    /// They were not. `menu_hints` predates the inspector and never learned
    /// `i`, while `choose_action` and `parse_target_input` both accept it —
    /// so the viewer that answers "what is actually on the battlefield,
    /// with counters and damage and combat role" was undiscoverable at the
    /// priority menu, the mulligan prompt, the bottoming prompt, the
    /// cleanup discard, the trigger ordering and every target chooser. The
    /// three combat prompts kept their own copy of the string and did
    /// advertise it, so a player who never fought a combat never learned
    /// the key existed.
    #[test]
    fn every_pane_key_the_reader_accepts_is_advertised() {
        let priority = vec![MenuLabel::plain("Pass priority"), MenuLabel::plain("Concede")];
        let chooser = vec![
            MenuLabel::plain("Ambush Viper 2/1 (opp)"),
            MenuLabel::plain("Cancel the cast"),
        ];
        let mandatory = vec![MenuLabel::plain("Discard Forest")];

        for labels in [&priority, &chooser, &mandatory] {
            for has_right in [true, false] {
                let hints = CliPlayer::menu_hints(labels, has_right);
                for (k, what) in VIEWERS {
                    assert!(hints.contains(&format!("[{k}={what}]")),
                        "the reader steps into {what} on {k:?}; the line says {hints:?}");
                }
                // And the width-dependent one is advertised exactly when it
                // can open (#107): the right panel is where the box lives.
                assert_eq!(hints.contains("[/=search]"), has_right,
                    "at has_right={has_right}: {hints:?}");
            }
        }

        // The reader's side of the same set, at a target chooser.
        for (k, _) in VIEWERS {
            assert_eq!(
                CliPlayer::parse_target_input(&k.to_string(), 3, ChooserRows::DoneThenCancel),
                TargetInput::Panel(*k),
                "the reader accepts every key the line advertises");
        }

        // The combat prompts advertise the same viewers, from the same
        // table — they differ only in the pager key, because `p` at the
        // blockers prompt is already a pairing.
        for page_key in ['p', 'b'] {
            let hints = viewer_hints(page_key);
            for (k, what) in VIEWERS {
                assert!(hints.contains(&format!("[{k}={what}]")), "{hints:?}");
            }
            assert!(hints.contains(&format!("[m/{page_key}=page]")), "{hints:?}");
        }
    }

    /// Issue #288: the key that abandons a cast has to be advertised on the
    /// screen the player is staring at.
    #[test]
    fn a_target_chooser_advertises_its_exit() {
        let chooser = vec![
            MenuLabel::plain("Ambush Viper 2/1 (opp)"),
            MenuLabel::plain("Cancel the cast"),
        ];
        assert!(CliPlayer::menu_hints(&chooser, true).contains("[enter=cancel]"));
        assert!(CliPlayer::menu_hints(&chooser, false).contains("[enter=cancel]"));

        // The priority menu keeps its own hint, and a menu that merely has a
        // "Cancel cast" ROW (the resolution menu) is not a chooser.
        let priority = vec![MenuLabel::plain("Pass priority"), MenuLabel::plain("Concede")];
        assert!(CliPlayer::menu_hints(&priority, true).contains("[enter=pass]"));
        assert!(!CliPlayer::menu_hints(&priority, true).contains("[enter=cancel]"));
        let resolution = vec![MenuLabel::plain("Pay {1}"), MenuLabel::plain("Cancel cast")];
        assert!(!CliPlayer::menu_hints(&resolution, true).contains("[enter="));
    }

    /// Issue #287: `N` and `N>pwM` draw on two index spaces (CR 508.1b —
    /// each attacker is sent at the defending player or at a planeswalker
    /// that player controls). The refusal names the half that was actually
    /// wrong; a legal creature index is never blamed for a mistyped `pwM`.
    #[test]
    fn a_mistyped_planeswalker_index_is_refused_as_a_planeswalker_index() {
        let msg = CliPlayer::attack_index_error(&[], &[((0, "0"), (1, "1"))], 2, 1)
            .expect("pw1 is out of range");
        assert!(msg.contains("pw1"), "names the bad planeswalker index: {msg}");
        assert!(msg.contains("pw0"), "points at the one that exists: {msg}");
        assert!(!msg.contains("Invalid attacker"), "attacker 0 was legal: {msg}");
        assert!(!msg.contains("0-1"), "the attacker range is not the answer: {msg}");
    }

    /// The zero-planeswalker case: `0>pw0` where the defender controls none
    /// used to answer "Invalid attacker(s): 0. Valid range is 0-0."
    #[test]
    fn a_walker_attack_with_no_planeswalkers_says_there_are_none() {
        let msg = CliPlayer::attack_index_error(&[], &[((0, "0"), (0, "0"))], 1, 0)
            .expect("there is no pw0");
        assert!(msg.contains("pw0"), "got {msg}");
        assert!(msg.contains("controls none"), "got {msg}");
        assert!(!msg.contains("Invalid attacker"), "got {msg}");
    }

    /// The half that was already right must not swing the other way.
    #[test]
    fn an_out_of_range_creature_index_is_still_refused_as_an_attacker_index() {
        assert_eq!(CliPlayer::attack_index_error(&[(5, "5")], &[], 2, 1).as_deref(),
            Some("Invalid attacker(s): 5. Valid range is 0-1."));
        assert_eq!(CliPlayer::attack_index_error(&[], &[((5, "5"), (0, "0"))], 2, 1).as_deref(),
            Some("Invalid attacker(s): 5. Valid range is 0-1."),
            "a bad creature index inside an N>pwM token is still a creature-index error");
        assert!(CliPlayer::attack_index_error(&[], &[((5, "5"), (9, "9"))], 2, 1).unwrap()
            .contains("Invalid attacker(s): 5"),
            "with both halves wrong the creature half is named first");
        assert_eq!(CliPlayer::attack_index_error(&[(0, "0"), (1, "1")], &[((0, "0"), (0, "0"))], 2, 1), None,
            "every index names something on the screen");
    }

    /// Issue #562: `str::parse` normalizes `+7` and `007` to 7 before the
    /// range check, and four of the nine numeric readers echoed the parsed
    /// value. On the bottoming screen `0 7`, `007` and `0,7` produced one
    /// byte-identical refusal, none of which was the line that had been
    /// typed — and #322 turns an unbound keystroke between two digits into
    /// a space, so `0<Tab>7` and `07` are two different inputs the player
    /// could not tell apart from the answer.
    ///
    /// Ordinary input keeps its shape; only the forms that survived
    /// normalization say so.
    #[test]
    fn a_refusal_names_the_token_that_was_typed() {
        assert_eq!(refused_number("7", 7), "7", "the ordinary case is unchanged");
        assert_eq!(refused_number("007", 7), "'007' (read as 7)");
        assert_eq!(refused_number("+7", 7), "'+7' (read as 7)");
        // Quoted through `quote_input`, so a control character or a very
        // long token cannot scribble on the frame (#282, #283).
        assert!(refused_number(&"9".repeat(80), 999).contains('\u{2026}'),
            "a long token is clipped like every other echo");
    }

    /// The four readers that echoed the parsed number, each now naming the
    /// token. One test rather than four, because it is one property.
    #[test]
    fn every_numeric_reader_names_the_typed_token_when_it_differs() {
        // The card-set screen: bottoming, the cleanup discard, an "up to
        // N" slot, exile-from-graveyard, pile division.
        let SetInput::Invalid(msg) = CliPlayer::parse_card_set_input("007", 7, false) else {
            panic!("7 is out of range for 0-6")
        };
        assert!(msg.contains("'007' (read as 7)"), "{msg}");

        // The ordering screen: trigger order.
        let OrderInput::Invalid(msg) = CliPlayer::parse_order_input("0 007", 2) else {
            panic!("7 is out of range for 0-1")
        };
        assert!(msg.contains("'007' (read as 7)"), "{msg}");

        // Declare blockers.
        let msg = CliPlayer::parse_block_pair("007:0", 2, 3).unwrap_err();
        assert!(msg.contains("'007' (read as 7)"), "{msg}");
        let msg = CliPlayer::parse_block_pair("0:009", 2, 3).unwrap_err();
        assert!(msg.contains("'009' (read as 9)"), "{msg}");

        // Declare attackers, both halves of an `N>pwM` token.
        let msg = CliPlayer::attack_index_error(&[(7, "007")], &[], 1, 1)
            .expect("7 is out of range for 0-0");
        assert!(msg.contains("'007' (read as 7)"), "{msg}");
        let msg = CliPlayer::attack_index_error(&[], &[((0, "0"), (9, "009"))], 1, 1)
            .expect("pw9 is out of range for pw0-pw0");
        assert!(msg.contains("'009' (read as 9)"), "{msg}");

        // And the ordinary forms are untouched, so the messages still read
        // as sentences.
        assert_eq!(CliPlayer::parse_block_pair("2:0", 2, 3).unwrap_err(),
            "No blocker 2. Your blockers are 0-1.");
        assert_eq!(CliPlayer::attack_index_error(&[(5, "5")], &[], 2, 1).as_deref(),
            Some("Invalid attacker(s): 5. Valid range is 0-1."));
    }

    /// Issue #289: `2:0` is a well-formed pair whose blocker index is a live
    /// index in the OTHER list on the same screen. The range guard used to
    /// ride on the parse's match arm, so it was answered by demonstrating
    /// the syntax it had just used correctly.
    #[test]
    fn an_out_of_range_blocker_index_is_refused_by_name_and_range() {
        let e = CliPlayer::parse_block_pair("2:0", 2, 3).unwrap_err();
        assert_eq!(e, "No blocker 2. Your blockers are 0-1.");
        assert!(!e.contains("blocker:attacker"),
            "an in-range-looking pair is not a syntax error: {e}");
    }

    /// And the two lists are not swapped — which is exactly the mistake the
    /// attack prompt made for `pw` indices.
    #[test]
    fn an_out_of_range_attacker_index_names_the_attacker_list() {
        assert_eq!(CliPlayer::parse_block_pair("0:9", 4, 1).unwrap_err(),
            "No attacker 9. Attackers are 0-0.");
        assert_eq!(CliPlayer::parse_block_pair("4:0", 4, 1).unwrap_err(),
            "No blocker 4. Your blockers are 0-3.");
    }

    /// Reclassifying the range failures must not reclassify the real syntax
    /// failures.
    #[test]
    fn a_genuinely_malformed_block_pair_still_gets_the_syntax_message() {
        for p in [":0", "0:", "0:0:0", "abc:0", "-1:0", "0", "::"] {
            assert_eq!(CliPlayer::parse_block_pair(p, 4, 4).unwrap_err(),
                "Invalid. Use 'blocker:attacker' pairs like '0:0 1:1'.",
                "{p} is a syntax error");
        }
    }

    /// The happy path still maps blocker-first, attacker-second, and an
    /// empty combat list never underflows a range message.
    #[test]
    fn a_well_formed_in_range_block_pair_resolves_to_its_two_indices() {
        assert_eq!(CliPlayer::parse_block_pair("1:0", 4, 1), Ok((1, 0)));
        assert_eq!(CliPlayer::parse_block_pair("0:0", 1, 1), Ok((0, 0)));
        assert_eq!(CliPlayer::parse_block_pair("0:0", 0, 0).unwrap_err(),
            "You have no blockers.");
        assert_eq!(CliPlayer::parse_block_pair("0:0", 1, 0).unwrap_err(),
            "There are no attackers.");
    }

    /// #1027: rows are measured in display columns, so a quoted run of wide
    /// characters wraps inside its pane instead of printing over the
    /// border; ASCII wraps exactly as before, at spaces.
    #[test]
    fn word_wrap_measures_rows_in_columns() {
        let wide = format!("Invalid input '{}' \u{2014} enter a number 0-1", "\u{4e00}".repeat(20));
        let rows = CliPlayer::word_wrap(&wide, 57);
        assert!(rows.iter().all(|r| str_cols(r) <= 57), "{rows:?}");
        assert_eq!(rows.concat().replace(' ', ""), wide.replace(' ', ""), "nothing lost: {rows:?}");
        // A run of wide characters with no space is cut between characters,
        // never mid-character, and a character wider than the row is cut alone.
        let run = "\u{4e00}".repeat(10);
        assert_eq!(CliPlayer::word_wrap(&run, 5), vec!["\u{4e00}\u{4e00}", "\u{4e00}\u{4e00}", "\u{4e00}\u{4e00}", "\u{4e00}\u{4e00}", "\u{4e00}\u{4e00}"]);
        assert_eq!(CliPlayer::word_wrap("\u{4e00}a", 1), vec!["\u{4e00}", "a"]);
        assert_eq!(CliPlayer::word_wrap("the quick brown fox", 9), vec!["the quick", "brown fox"]);
        // The LOG pane's early return measured characters too: 20 wide
        // characters are 20 characters and 40 columns (#1027's review).
        let entry = "\u{4e00}".repeat(20);
        let rows = CliPlayer::wrap_log_entry(&entry, 30);
        assert!(rows.len() > 1 && rows.iter().all(|r| str_cols(r) <= 30), "{rows:?}");
    }

    /// #1019: while a reader holds the screen's notice — a typed `concede`
    /// being asked about, or declined and not yet followed by a line the
    /// screen reads — a redraw paints none.
    #[test]
    fn a_held_notice_is_not_repainted() {
        assert_eq!(unheld(Some("Invalid input 'zz'")), Some("Invalid input 'zz'"));
        NOTICE_HELD.with(|h| h.set(true));
        assert_eq!(unheld(Some("Invalid input 'zz'")), None);
        NOTICE_HELD.with(|h| h.set(false));
        assert_eq!(unheld(None), None);
    }

    /// #1017: a number too long to read is out of range on the attack and
    /// block screens too, named as typed, as 9 is — not a syntax lecture,
    /// and not "(read as 18446744073709551615)". A word is still invalid.
    #[test]
    fn a_number_too_long_to_read_is_out_of_range_on_the_combat_screens() {
        const BIG: &str = "99999999999999999999";
        assert_eq!(read_index(BIG), Some(usize::MAX));
        assert_eq!((read_index("7"), read_index("x"), read_index(""), read_index("-1")), (Some(7), None, None, None));
        assert_eq!(CliPlayer::parse_block_pair(&format!("0:{BIG}"), 2, 1).unwrap_err(),
            format!("No attacker '{BIG}'. Attackers are 0-0."));
        assert_eq!(CliPlayer::parse_block_pair(&format!("{BIG}:0"), 2, 1).unwrap_err(),
            format!("No blocker '{BIG}'. Your blockers are 0-1."));
        assert!(CliPlayer::parse_block_pair("0:x", 2, 1).unwrap_err().starts_with("Invalid. Use"));
        assert_eq!(CliPlayer::attack_index_error(&[(read_index(BIG).unwrap(), BIG)], &[], 2, 1).as_deref(),
            Some(format!("Invalid attacker(s): '{BIG}'. Valid range is 0-1.").as_str()));
        let walker = CliPlayer::attack_index_error(&[], &[((0, "0"), (read_index(BIG).unwrap(), BIG))], 2, 1).unwrap();
        assert!(walker.contains(&format!("pw'{BIG}'")) && !walker.contains("18446744073709551615"), "{walker}");
    }

    /// The CARDS panel prints its own keyword line and its own flashback
    /// line; the oracle text must not repeat either of them.
    ///
    /// The old filter matched only a line that was exactly one keyword name,
    /// so Elite Inquisitor's "First strike, vigilance" printed under the
    /// generated "First strike, Vigilance", and every flashback card printed
    /// its cost twice within four lines — in a ~22-column panel, where Army
    /// of the Damned's box was entirely consumed by two copies of its
    /// flashback cost plus reminder text (issue #265).
    #[test]
    fn the_cards_panel_does_not_repeat_keywords_or_the_flashback_cost() {
        // A keyword line naming more than one keyword — the Elite Inquisitor
        // case. Dropped; the real rules text is kept.
        let inquisitor = "First strike, vigilance\n\
                          Protection from Vampires, from Werewolves, and from Zombies";
        let kept = CliPlayer::card_panel_oracle_lines(inquisitor, false);
        assert_eq!(kept, vec!["Protection from Vampires, from Werewolves, and from Zombies"],
            "the duplicated keyword line goes, the rules text stays: {kept:?}");

        // The flashback line, with its reminder text — the Army of the Damned
        // case. Dropped only when the panel prints its own flashback line.
        let army = "Create thirteen tapped 2/2 black Zombie creature tokens.\n\
                    Flashback {7}{B}{B}{B} (You may cast this card from your \
                    graveyard for its flashback cost. Then exile it.)";
        let kept = CliPlayer::card_panel_oracle_lines(army, true);
        assert_eq!(kept.len(), 1, "only the real text survives: {kept:?}");
        assert!(kept[0].starts_with("Create thirteen"), "{kept:?}");

        // With no generated flashback line there is nothing to duplicate, so
        // the oracle's own line is the only record and must be kept.
        let kept = CliPlayer::card_panel_oracle_lines(army, false);
        assert_eq!(kept.len(), 2, "nothing is dropped with no flashback line: {kept:?}");

        // The single-keyword case the old filter did handle still works, in
        // both the bare and trailing-comma forms.
        for line in ["Flying", "flying", "Flying,", "Deathtouch"] {
            assert!(CliPlayer::card_panel_oracle_lines(line, false).is_empty(),
                "{line:?} is already on the keyword line");
        }

        // A line that merely mentions a keyword is rules text, not a repeat.
        let mentions = "Target creature gains flying until end of turn.";
        assert_eq!(CliPlayer::card_panel_oracle_lines(mentions, false), vec![mentions],
            "a sentence about a keyword is not a keyword line");
        let flashback_prose = "Whenever you cast a spell with flashback, draw a card.";
        assert_eq!(CliPlayer::card_panel_oracle_lines(flashback_prose, true), vec![flashback_prose],
            "a sentence mentioning flashback is not the flashback line");
    }

    /// #865: the opponent's floating mana is on its status line; nothing
    /// else on the screen says it.
    #[test]
    fn the_opponents_floating_mana_is_on_its_status_line() {
        let mut v = view(Step::Draw, 32, false);
        v.opponents = vec![mtg_engine::view::OpponentView {
            id: PlayerId(1), life: 20, hand_size: 7, library_size: 53,
            mana_pool: ManaPool::new(), mulligan_count: 0,
        }];
        assert!(!CliPlayer::opponent_stats(&v, 200).contains("mana"), "{}", CliPlayer::opponent_stats(&v, 200));
        v.opponents[0].mana_pool.add(mtg_engine::types::ManaType::Black, 1);
        v.opponents[0].mana_pool.add(mtg_engine::types::ManaType::Blue, 2);
        let stats = CliPlayer::opponent_stats(&v, 200);
        assert!(stats.starts_with("▸ Opp: 20hp  mana Blue:2 Black:1  53lib"), "{stats}");
        // An 80-column terminal's panel shortens the line before it cuts
        // anything: every kind and every count stays (#995's review).
        let narrow = CliPlayer::middle_panel_width_at(80);
        v.opponents[0].mana_pool.add(mtg_engine::types::ManaType::Green, 1);
        let stats = CliPlayer::opponent_stats(&v, narrow);
        assert!(str_cols(&stats) <= narrow, "{stats:?} in {narrow} columns");
        assert!(stats.contains("2U") && stats.contains("1B") && stats.contains("1G") && stats.contains("53lib")
            && stats.contains("7hand") && stats.contains("0cast"), "{stats:?}");
    }

    /// #995's review: the "(+N permanents unshown)" note was added after the
    /// line's form was chosen for the whole panel, and pushed the hand and
    /// cast counts past the clip. The form is chosen for the room the note
    /// leaves.
    #[test]
    fn the_unshown_note_leaves_the_counts_their_room() {
        let w = CliPlayer::middle_panel_width_at(80);
        let mut v = view(Step::Draw, 32, false);
        v.opponents = vec![mtg_engine::view::OpponentView {
            id: PlayerId(1), life: 20, hand_size: 9, library_size: 40,
            mana_pool: ManaPool::new(), mulligan_count: 0,
        }];
        v.opponents[0].mana_pool.add(mtg_engine::types::ManaType::Green, 2);
        let line = CliPlayer::status_with_unshown(|room| CliPlayer::opponent_stats(&v, room), 12, 0, w);
        assert!(str_cols(&line) <= w && line.contains("9hand") && line.contains("cast") && line.contains("+12"),
            "{line:?} in {w} columns");
        // Room for the note's words: they are kept.
        let wide = CliPlayer::status_with_unshown(|room| CliPlayer::opponent_stats(&v, room), 12, 0, 120);
        assert!(wide.contains("+12 permanents unshown") && wide.contains("9hand"), "{wide:?}");
        // Nothing hidden: the line as it was.
        assert_eq!(CliPlayer::status_with_unshown(|room| CliPlayer::opponent_stats(&v, room), 0, 0, w),
            CliPlayer::opponent_stats(&v, w));
    }

    /// #995's review: six kinds floating beside double-digit zones ran the
    /// opponent's line to about 98 columns, and the panel's clip cut every
    /// count after the mana with nothing saying so. It fits in letters.
    #[test]
    fn six_kinds_floating_keep_every_count_on_the_opponents_line() {
        use mtg_engine::types::ManaType;
        let mut v = view(Step::Draw, 32, false);
        v.opponents = vec![mtg_engine::view::OpponentView {
            id: PlayerId(1), life: 20, hand_size: 9, library_size: 40,
            mana_pool: ManaPool::new(), mulligan_count: 0,
        }];
        for (t, n) in [(ManaType::White, 2), (ManaType::Blue, 2), (ManaType::Black, 2),
            (ManaType::Red, 3), (ManaType::Green, 2), (ManaType::Colorless, 2)] {
            v.opponents[0].mana_pool.add(t, n);
        }
        // Your own row falls back to letters only where the names do not fit.
        let tight = CliPlayer::your_mana_row(&v.opponents[0].mana_pool, 40);
        assert!(str_cols(&tight) <= 40 && tight.contains("2C"), "{tight:?} in 40 columns");
        for cols in [80, 120] {
            let w = CliPlayer::middle_panel_width_at(cols);
            let stats = CliPlayer::opponent_stats(&v, w);
            assert!(str_cols(&stats) <= w, "{stats:?} in {w} columns");
            for part in ["2W", "2U", "2B", "3R", "2G", "2C", "40lib", "9hand", "cast"] {
                assert!(stats.contains(part), "{part} is gone from {stats:?} in {w} columns");
            }
            let mine = CliPlayer::your_mana_row(&v.opponents[0].mana_pool, w);
            assert!(str_cols(&mine) <= w && (mine.contains("Colorless:2") || mine.contains("2C")), "{mine:?} in {w} columns");
        }
    }

    pub(crate) fn view(step: Step, turn_number: u32, our_turn: bool) -> GameView {
        let you = PlayerId(0);
        GameView {
            stack_puts: 0,
            opponent_stack_puts: 0,
            you,
            your_hand: vec![],
            your_life: 20,
            your_mana_pool: ManaPool::new(),
            your_library_size: 40,
            your_library_cards: vec![],
            your_mulligan_count: 0,
            opponents: vec![],
            battlefield: vec![],
            graveyards: vec![],
            stack: vec![],
            exile: vec![],
            first_strike_damage_step: false,
            creature_died_this_turn: false,
            spells_cast_this_turn: vec![],
            turn_effects: vec![],
            double_faces: Default::default(),
            nameable_cards: Default::default(),
            step,
            active_player: if our_turn { you } else { PlayerId(1) },
            priority_player: Some(you),
            turn_number,
            display_log: vec![],
            full_log: vec![],
            revealed_names: HashMap::new(),
        }
    }

    fn graveyard_card(id: u64, name: &str, owner: u8) -> mtg_engine::view::CardView {
        mtg_engine::view::CardView {
            object_id: ObjectId(id),
            card_id: mtg_engine::ids::CardId(u32::try_from(id).unwrap()),
            name: name.to_string(),
            cost: None,
            supertypes: vec![],
            card_types: vec![],
            power: None,
            toughness: None,
            oracle_text: String::new(),
            owner: PlayerId(owner),
            flashback_costs: vec![],
        }
    }

    /// The headings of a zone view, in the order they are laid out.
    fn headings(lines: &[InfoLine]) -> Vec<String> {
        lines.iter().filter_map(|l| match l {
            InfoLine::Bold(t) => Some(t.clone()),
            _ => None,
        }).collect()
    }

    /// Issue #367: `g` walked `view.graveyards`, which is built by iterating
    /// `state.players` and so is p0-first by construction, and labelled each
    /// block after the fact — so the same key in the same game put "your"
    /// graveyard at the top for p0 and at the bottom for p1, while `e` two
    /// functions away always put yours first. Every other pane is anchored
    /// to the player looking: `▸ You:` at the foot of the battlefield,
    /// "Your permanents:" at the head of the inspector.
    ///
    /// Checked from the seat the view is p0-first for, which is the one that
    /// used to read backwards.
    #[test]
    fn a_zone_viewer_puts_your_side_first_whichever_seat_is_looking() {
        let mut v = view(Step::PrecombatMain, 1, true);
        v.you = PlayerId(1);
        // As the engine builds it: p0 first, whoever is looking.
        v.graveyards = vec![
            (PlayerId(0), vec![graveyard_card(1, "Dream Twist", 0)]),
            (PlayerId(1), vec![graveyard_card(2, "Geistflame", 1)]),
        ];
        v.exile = vec![
            graveyard_card(3, "Sever the Bloodline", 0),
            graveyard_card(4, "Elder Cathar", 1),
        ];

        assert_eq!(headings(&CliPlayer::graveyard_lines(&v)),
            vec![" Your graveyard (1):".to_string(), " Opponent's graveyard (1):".to_string()],
            "the seat looking reads its own pile first, as it does in `e`");
        assert_eq!(headings(&CliPlayer::exile_lines(&v)),
            vec![" Your exile (1):".to_string(), " Opponent's exile (1):".to_string()]);

        // And the card under each heading is that side's, not the other's:
        // an order that is right by accident of labelling is not right.
        let gy = CliPlayer::graveyard_lines(&v);
        assert!(matches!(&gy[1], InfoLine::Mana(t) if t.starts_with("Geistflame")),
            "your own card is under your own heading, got {:?}", &gy[1]);

        // The other seat sees the mirror image of the same game.
        v.you = PlayerId(0);
        assert_eq!(headings(&CliPlayer::graveyard_lines(&v)),
            vec![" Your graveyard (1):".to_string(), " Opponent's graveyard (1):".to_string()]);
        let gy = CliPlayer::graveyard_lines(&v);
        assert!(matches!(&gy[1], InfoLine::Mana(t) if t.starts_with("Dream Twist")),
            "got {:?}", &gy[1]);
    }

    /// An empty side is still a headed block with a count, on both sides and
    /// in both viewers — the shape the two used to build separately.
    #[test]
    fn a_zone_viewer_heads_an_empty_side_too() {
        let v = view(Step::PrecombatMain, 1, true);
        for lines in [CliPlayer::graveyard_lines(&v), CliPlayer::exile_lines(&v)] {
            assert_eq!(headings(&lines).len(), 2);
            assert!(matches!(&lines[1], InfoLine::Plain(t) if t.trim() == "(empty)"));
        }
    }

    pub(crate) fn legal(actions: Vec<Action>) -> LegalActions {
        LegalActions {
            actions,
            combat_prompt: None,
            castable_spells: vec![],
            activatable_abilities: vec![],
            context: None,
            resolution_prompt: None,
            set_prompt: None,
            mana_ability_copies: vec![],
            not_again: vec![],
        }
    }

    fn cast(id: u64) -> Action {
        Action::CastSpell {
            object_id: ObjectId(id),
            targets: vec![],
            sacrifice: None,
            exile_count: None,
            exile_ids: vec![],
            alternative_cost: None,
            tap_plan: vec![],
        }
    }

    fn pass_concede_plus(mut extra: Vec<Action>) -> LegalActions {
        let mut actions = vec![Action::PassPriority, Action::Concede];
        actions.append(&mut extra);
        legal(actions)
    }

    /// `creature`, declared as an attacker.
    fn attacker(id: u64, name: &str, controller: u8) -> mtg_engine::view::PermanentView {
        let mut c = creature(id, name, controller);
        c.attacking = Some(mtg_engine::view::AttackTarget::Player(PlayerId(0)));
        c
    }

    /// Issue #255: paging was forward-only, so overshooting a 253-name list
    /// meant pressing `m` eleven more times to wrap back around to it.
    #[test]
    fn a_menu_pages_backwards_too() {
        // Ten one-line items in a five-line pane: four to a page once the
        // marker has its line.
        let ten = [1usize; 10];
        assert_eq!(CliPlayer::prev_menu_offset_lines(&ten, 5, 4, 1), 0);
        assert_eq!(CliPlayer::prev_menu_offset_lines(&ten, 5, 8, 1), 4);
        // From the top, back to the last page — the last four rows.
        assert_eq!(CliPlayer::prev_menu_offset_lines(&ten, 5, 0, 1), 6);
        // A menu that fits has one page, and `p` stays on it.
        assert_eq!(CliPlayer::prev_menu_offset_lines(&[1; 4], 5, 0, 1), 0);
        assert_eq!(CliPlayer::prev_menu_offset_lines(&[], 5, 0, 1), 0);
        // Round trip: forwards then backwards is where you started.
        let mut off = 0;
        for _ in 0..2 { off = CliPlayer::next_menu_offset(off, 4, 10); }
        assert_eq!(off, 8);
        for _ in 0..2 { off = CliPlayer::prev_menu_offset_lines(&ten, 5, off, 1); }
        assert_eq!(off, 0);
    }


    /// Issue #260: the truncation marker is the LAST row a short pane
    /// sacrifices, not the first — a menu that does not fit has to say so,
    /// or the pane reads as a game that has stopped asking (#76).
    #[test]
    fn a_menu_too_tall_for_the_pane_still_says_so() {
        // Two rows for a 32-entry menu: one option and the marker.
        let (offset, shown, paged) = CliPlayer::menu_page(32, 2, 0);
        assert_eq!((offset, shown, paged), (0, 1, true),
            "one option and a row left for the marker");

        // One row is not enough for both, and the marker is what survives —
        // the caller draws it after the options, guarded on the pane bottom.
        let (_, shown, paged) = CliPlayer::menu_page(32, 1, 0);
        assert!(paged, "still paged");
        assert_eq!(shown, 1);

        // A menu that fits keeps every row and draws no marker.
        assert_eq!(CliPlayer::menu_page(2, 20, 0), (0, 2, false));
    }

    /// Issue #259: X is announced as the spell is cast (CR 601.2b) and the
    /// stack is a public zone (CR 400.2), so both seats are entitled to it.
    /// A Devil's Play for 12 and one for 0 used to be character-for-character
    /// identical on screen.
    #[test]
    fn a_stack_entry_shows_its_announced_x() {
        let v = view(Step::PrecombatMain, 15, true);
        let mut item = mtg_engine::view::StackItemView {
            object_id: ObjectId(22),
            card_id: mtg_engine::ids::CardId(0),
            name: "Devil's Play".to_string(),
            source_id: Some(ObjectId(22)),
            controller: PlayerId(0),
            targets: vec![],
            x_value: Some(3),
            cost: None, supertypes: vec![], card_types: vec![],
            power: None, toughness: None, oracle_text: String::new(), resolving: false,
        };
        assert_eq!(CliPlayer::stack_entry_headline(&v, &item), "Devil's Play (#22) (X=3) (you)");
        item.x_value = Some(0);
        assert_eq!(CliPlayer::stack_entry_headline(&v, &item), "Devil's Play (#22) (X=0) (you)");

        // A spell without an X says nothing about one.
        item.x_value = None;
        item.name = "Geistflame".to_string();
        item.controller = PlayerId(1);
        assert_eq!(CliPlayer::stack_entry_headline(&v, &item), "Geistflame (#22) (opp)");
    }

    /// Issue #620: the STACK pane clipped a target line at its width, and
    /// "Shimmering Grotto (opp) (#82)" came out as "... (#8" — the id of a
    /// different object. A target line wraps now, every line fits, and the
    /// id arrives whole at every width the pane can have.
    #[test]
    fn a_stack_target_line_wraps_rather_than_cutting_its_id() {
        let mut v = view(Step::PrecombatMain, 9, true);
        let mut grotto = creature(82, "Shimmering Grotto", 1);
        grotto.card_types = vec![CardType::Land];
        grotto.effective_power = None;
        grotto.effective_toughness = None;
        v.battlefield = vec![grotto];
        let target = Target::Object(ObjectId(82));
        let whole = CliPlayer::stack_target_line(&v, &target);
        assert_eq!(whole, " -> Shimmering Grotto (opp) (#82)");
        for width in 12..=60 {
            let lines = CliPlayer::stack_target_pane_lines(&v, &target, width);
            for l in &lines {
                assert!(str_cols(l) <= width, "width {width}: {l:?} overflows the pane");
            }
            assert!(lines.iter().any(|l| l.trim_end().ends_with("(#82)")),
                "width {width}: the id is printed whole: {lines:?}");
            assert!(!lines.iter().any(|l| l.trim_end().ends_with("(#8")),
                "width {width}: never a shorter, different id: {lines:?}");
            assert!(lines[0].starts_with(" -> ") && lines[1..].iter().all(|l| l.starts_with("    ")),
                "width {width}: continuation lines hang under the arrow: {lines:?}");
        }
    }

    fn stack_item(name: &str, source: u64, targets: Vec<Target>) -> mtg_engine::view::StackItemView {
        mtg_engine::view::StackItemView {
            object_id: ObjectId(0),
            card_id: mtg_engine::ids::CardId(0),
            name: name.to_string(),
            source_id: Some(ObjectId(source)),
            controller: PlayerId(1),
            targets,
            x_value: None,
            cost: None, supertypes: vec![], card_types: vec![],
            power: None, toughness: None, oracle_text: String::new(), resolving: false,
        }
    }

    /// Issue #959: one object on the stack whose target line did not fit was
    /// printed without it and then counted again in "… 1 more", which reads
    /// as a second object. The pane at 80x24 is 15 wide and 8 tall.
    #[test]
    fn a_stack_entry_cut_by_the_pane_is_not_counted_as_another_object() {
        let mut v = view(Step::PrecombatMain, 9, true);
        v.stack = vec![stack_item(
            "Selhoff Occultist's triggered ability (target player mills a card)",
            82, vec![Target::Player(PlayerId(0))])];
        let (rows, marker) = CliPlayer::stack_pane_rows(&v, 15, 8);
        let marker = marker.expect("the entry does not fit, and the marker says so");
        assert!(!marker.contains("1 more"), "one object is not \"1 more\": {marker:?}");
        assert!(marker.contains("cut"), "it says the entry is cut: {marker:?}");
        assert!(rows.len() <= 7, "the rows stay above the marker's row: {rows:?}");
        assert!(rows.iter().all(|(l, _)| str_cols(l) <= 15), "{rows:?}");

        // With room for it whole, no marker at all.
        let (rows, marker) = CliPlayer::stack_pane_rows(&v, 40, 8);
        assert_eq!(marker, None, "{rows:?}");
        assert!(rows.iter().any(|(l, dim)| *dim && l.contains("->")), "the target is shown: {rows:?}");
    }

    /// #959's second shape: four triggers, the top one taller than the pane.
    /// The marker counts the three that are not on screen, and an entry below
    /// the top is never printed in part.
    #[test]
    fn the_stack_pane_counts_only_what_it_does_not_show() {
        let mut v = view(Step::CombatDamage, 16, false);
        let long = "Undead Alchemist's mill-watcher trigger (exile Splinterfright (#102), create a 2/2 black Zombie token)";
        v.stack = (0..4).map(|i| stack_item(long, 40 + i, vec![])).collect();
        let (rows, marker) = CliPlayer::stack_pane_rows(&v, 15, 8);
        assert_eq!(rows.len(), 7, "the top entry fills the pane: {rows:?}");
        let marker = marker.unwrap();
        assert!(marker.contains("3 more"), "three are off screen, not four: {marker:?}");

        // Short entries: every one shown is whole, and the count is the rest.
        v.stack = (0..6).map(|i| stack_item("Bolt", 40 + i, vec![Target::Player(PlayerId(0))])).collect();
        let (rows, marker) = CliPlayer::stack_pane_rows(&v, 30, 2);
        assert_eq!(rows.len(), 1, "one row: the top entry, cut");
        assert_eq!(marker.as_deref(), Some(" … cut, 5 more — s to see them"), "clipped to 30");
        for body_h in 3..12 {
            let (rows, marker) = CliPlayer::stack_pane_rows(&v, 30, body_h);
            assert_eq!(rows.len() % 2, 0, "body_h {body_h}: no entry without its target: {rows:?}");
            let shown = rows.len() / 2;
            match marker {
                None => assert_eq!(shown, 6, "body_h {body_h}"),
                Some(m) => assert!(m.contains(&format!("{} more", 6 - shown)), "body_h {body_h}: {m:?}"),
            }
        }
    }

    /// Issue #555: CR 400.2 makes the stack public IN FULL, and it was the
    /// one public zone printing no object ids. Five simultaneous triggers
    /// from five same-named permanents were five byte-identical rows, on a
    /// board where exactly one of them would do anything — while the
    /// ordering prompt one keystroke earlier told all five apart by id
    /// (#116), and the log afterwards did too (#326). Only the screen
    /// recording the decision could not.
    ///
    /// The row is keyed on the SOURCE, not on the stack object: a trigger is
    /// not an object (CR 113.7a) and its `object_id` is a placeholder, which
    /// is why this needed a field rather than a format string.
    #[test]
    fn simultaneous_triggers_from_same_named_sources_are_told_apart_on_the_stack() {
        let v = view(Step::Upkeep, 15, true);
        let trigger = |source: u64| mtg_engine::view::StackItemView {
            object_id: ObjectId(0),
            card_id: mtg_engine::ids::CardId(0),
            name: "Merciless Predator's upkeep trigger (transform back if 2+ spells cast)"
                .to_string(),
            source_id: Some(ObjectId(source)),
            controller: PlayerId(0),
            targets: vec![],
            x_value: None,
            cost: None, supertypes: vec![], card_types: vec![],
            power: None, toughness: None, oracle_text: String::new(), resolving: false,
        };
        let rows: Vec<String> = [27, 31, 81, 82, 83].iter()
            .map(|&id| CliPlayer::stack_entry_headline(&v, &trigger(id)))
            .collect();

        assert_eq!(rows.iter().collect::<std::collections::HashSet<_>>().len(), 5,
            "five triggers, five distinguishable rows: {rows:?}");
        for (id, row) in [27, 31, 81, 82, 83].iter().zip(&rows) {
            assert!(row.contains(&format!("(#{id})")), "each names its source: {row}");
        }
    }

    /// The other half of #555: the chooser that picked a target named its
    /// rows by id, and the stack recording the choice did not — four
    /// `Merciless Predator 3/2 (your)` on the board and one on the stack,
    /// with no way to say which was chosen.
    #[test]
    fn a_stack_targets_line_names_which_permanent_was_chosen() {
        let mut v = view(Step::PrecombatMain, 15, true);
        v.battlefield.push(creature(27, "Merciless Predator", 0));
        v.battlefield.push(creature(31, "Merciless Predator", 0));

        let a = CliPlayer::stack_target_line(&v, &Target::Object(ObjectId(27)));
        let b = CliPlayer::stack_target_line(&v, &Target::Object(ObjectId(31)));
        assert!(a.contains("(#27)"), "got {a}");
        assert!(b.contains("(#31)"), "got {b}");
        assert_ne!(a, b, "two same-named permanents, two different lines");
    }

    /// Issue #295: the declare-attackers stop tested whether the opponent
    /// merely CONTROLLED a creature, so auto-pass stopped at a combat where
    /// they had declared no attackers at all, on a menu offering pass, a
    /// mana ability and concede.
    #[test]
    fn an_opponents_combat_with_no_attack_is_not_a_stop() {
        let mode = CliPlayer::new_pass_mode(&view(Step::Upkeep, 4, false));
        let mut v = view(Step::DeclareAttackers, 4, false);
        v.battlefield = vec![creature(9, "Bear", 1)];
        assert_eq!(CliPlayer::should_break_pass(&v, &pass_concede_plus(vec![]), &mode), None,
            "they control a creature but declared no attackers");

        v.battlefield = vec![attacker(9, "Bear", 1)];
        assert_eq!(CliPlayer::should_break_pass(&v, &pass_concede_plus(vec![]), &mode),
            Some(BreakReason::Attackers), "an actual attack is a stop");
    }

    /// Issue #799: a prompt with no Pass on it — the cleanup discard —
    /// ends auto-pass; a priority offer leaves it on.
    #[test]
    fn a_prompt_that_is_not_a_priority_offer_ends_auto_pass() {
        let mut cli = CliPlayer::new("p");
        let v = view(Step::EndStep, 3, true);
        cli.pass_mode = Some(CliPlayer::new_pass_mode(&v));
        cli.end_pass_mode_unless_priority(&pass_concede_plus(vec![]));
        assert!(cli.pass_mode.is_some(), "a priority offer keeps it on");
        cli.end_pass_mode_unless_priority(&legal(vec![Action::DiscardCards { cards: vec![] }, Action::Concede]));
        assert!(cli.pass_mode.is_none(), "the discard ends it");
    }

    /// Issue #798: an attacker of yours blocked is a stop, as it is for the
    /// LLM seat's pass-until and the page; an unblocked one is not.
    #[test]
    fn your_blocked_attacker_is_a_stop() {
        let mode = CliPlayer::new_pass_mode(&view(Step::DeclareAttackers, 4, true));
        let mut v = view(Step::DeclareBlockers, 4, true);
        let mut tusker = creature(30, "Kalonian Tusker", 0);
        tusker.attacking = Some(mtg_engine::view::AttackTarget::Player(PlayerId(1)));
        v.battlefield = vec![tusker.clone()];
        assert_eq!(CliPlayer::should_break_pass(&v, &pass_concede_plus(vec![]), &mode), None,
            "unblocked, nothing to stop for");
        tusker.blocked = true;
        v.battlefield = vec![tusker];
        assert_eq!(CliPlayer::should_break_pass(&v, &pass_concede_plus(vec![]), &mode),
            Some(BreakReason::Blocked), "blocked is a stop");
    }

    /// Issue #295: the postcombat-main stop's own rationale is a your-turn
    /// one ("removal on damaged creatures"), but it had no player test — so
    /// auto-pass engaged on the opponent's turn died at THEIR main phase 2,
    /// a phase and a turn short of where it was going, and then described it
    /// as "your postcombat main phase".
    #[test]
    fn the_postcombat_main_stop_is_your_own() {
        let mode = CliPlayer::new_pass_mode(&view(Step::Upkeep, 4, false));
        let theirs = view(Step::PostcombatMain, 4, false);
        assert_eq!(CliPlayer::should_break_pass(&theirs, &pass_concede_plus(vec![]), &mode), None,
            "the opponent's postcombat main is not a stop");

        let mode = CliPlayer::new_pass_mode(&view(Step::Upkeep, 6, true));
        let ours = view(Step::PostcombatMain, 6, true);
        assert_eq!(CliPlayer::should_break_pass(&ours, &pass_concede_plus(vec![]), &mode),
            Some(BreakReason::YourPostcombatMain));
    }

    /// Issue #294: the refusal used to be reconstructed by hunting the menu
    /// for the first actionable-looking row, so a prompt blocked by the
    /// postcombat-main stop was reported as having "a castable spell it would
    /// skip". Engaging and refusing now come from one predicate, so the
    /// reason is the one that actually blocked it.
    #[test]
    fn a_refusal_names_the_clause_that_blocked_it() {
        // Postcombat main with a castable spell: the stop is the phase, not
        // the spell. The message used to hunt the menu for the first
        // actionable-looking row and blame that instead (#294), and with an
        // empty hand it blamed a spell that was not there at all (#131).
        let v = view(Step::PostcombatMain, 6, true);
        for l in [pass_concede_plus(vec![cast(4)]), pass_concede_plus(vec![])] {
            let reason = CliPlayer::try_engage_auto_pass(&v, &l).err().expect("refused");
            assert_eq!(reason, BreakReason::YourPostcombatMain);
            assert!(!reason.describe().contains("spell"), "{}", reason.describe());
        }

        // A land play is its own stop, whatever else is on the menu (#39).
        let l = pass_concede_plus(vec![Action::PlayLand { object_id: ObjectId(3) }, cast(4)]);
        assert_eq!(CliPlayer::try_engage_auto_pass(&v, &l).err(), Some(BreakReason::LandPlay));

        // And an ordinary window with nothing to skip engages.
        let quiet = view(Step::EndStep, 6, false);
        assert!(CliPlayer::try_engage_auto_pass(&quiet, &pass_concede_plus(vec![])).is_ok());
    }

    // Issue #45: 'f' pressed on our own turn before our main phase must
    // still break at THIS turn's Main Phase 1 when a spell is castable
    // there — "next Main Phase 1" is this turn's, not next turn's.
    #[test]
    fn same_turn_main_phase_castable_spell_breaks_pass() {
        // f pressed at our Draw step of turn 9.
        let mode = CliPlayer::new_pass_mode(&view(Step::Draw, 9, true));
        // Reaching our own Main Phase 1 of the same turn with a castable
        // spell (and no land to play) must prompt.
        let v = view(Step::PrecombatMain, 9, true);
        assert_eq!(CliPlayer::should_break_pass(&v, &pass_concede_plus(vec![cast(1)]), &mode),
            Some(BreakReason::TargetMainPhase));
    }

    // Issue #45 companion: even with nothing castable, our own Main
    // Phase 1 of the press turn is "our next Main Phase 1" — stop there.
    #[test]
    fn same_turn_main_phase_breaks_pass_when_pressed_before_main() {
        let mode = CliPlayer::new_pass_mode(&view(Step::Upkeep, 9, true));
        let v = view(Step::PrecombatMain, 9, true);
        assert_eq!(CliPlayer::should_break_pass(&v, &pass_concede_plus(vec![]), &mode),
            Some(BreakReason::TargetMainPhase));
    }

    // A target Main Phase 1 that went by unseen (pass-only, passed by the
    // engine) ends auto-pass at the next priority: it ran on into the
    // following turn (#972).
    #[test]
    fn an_unseen_target_main_phase_still_ends_the_pass() {
        // f on the opponent's turn 8; our turn 9's main phase was never shown.
        let mode = CliPlayer::new_pass_mode(&view(Step::EndStep, 8, false));
        let nothing = pass_concede_plus(vec![]);
        assert_eq!(CliPlayer::should_break_pass(&view(Step::Upkeep, 9, true), &nothing, &mode), None);
        assert_eq!(CliPlayer::should_break_pass(&view(Step::EndStep, 9, true), &nothing, &mode),
            Some(BreakReason::TargetMainPassed));
        assert_eq!(CliPlayer::should_break_pass(&view(Step::EndStep, 10, false), &nothing, &mode),
            Some(BreakReason::TargetMainPassed));
        // f at our own main phase: the opponent's next turn is on the way.
        let mode = CliPlayer::new_pass_mode(&view(Step::PrecombatMain, 6, true));
        assert_eq!(CliPlayer::should_break_pass(&view(Step::EndStep, 7, false), &nothing, &mode), None);
        assert_eq!(CliPlayer::should_break_pass(&view(Step::EndStep, 9, false), &nothing, &mode),
            Some(BreakReason::TargetMainPassed));
    }

    // 'f' pressed AT our Main Phase 1 is a deliberate skip of the rest of
    // this turn: the same turn's later steps must not re-break for spells.
    #[test]
    fn press_at_main_phase_still_skips_rest_of_turn() {
        let mode = CliPlayer::new_pass_mode(&view(Step::PrecombatMain, 6, true));
        let v = view(Step::EndStep, 6, true);
        assert_eq!(CliPlayer::should_break_pass(&v, &pass_concede_plus(vec![cast(1)]), &mode), None);
        // ...but next turn's upkeep with a castable spell breaks, as before.
        let v = view(Step::Upkeep, 7, true);
        assert_eq!(CliPlayer::should_break_pass(&v, &pass_concede_plus(vec![cast(1)]), &mode),
            Some(BreakReason::MeaningfulAction));
    }

    // Issue #48: pressing 'f' on a prompt that already offers a land play
    // (or a castable spell alongside it) must not engage-and-pass — that
    // would silently discard the land drop before any break check runs.
    #[test]
    fn press_with_land_play_on_offer_refuses_to_engage() {
        let v = view(Step::PrecombatMain, 6, true);
        let l = pass_concede_plus(vec![
            Action::PlayLand { object_id: ObjectId(3) },
            cast(4),
        ]);
        assert_eq!(CliPlayer::try_engage_auto_pass(&v, &l).err(), Some(BreakReason::LandPlay));
    }

    // Issue #48 companion: with no land play on offer, 'f' at our own Main
    // Phase 1 is a deliberate skip and must still engage.
    #[test]
    fn press_at_own_main_without_land_engages() {
        let v = view(Step::PrecombatMain, 6, true);
        let l = pass_concede_plus(vec![cast(4)]);
        assert!(CliPlayer::try_engage_auto_pass(&v, &l).is_ok());
    }

    #[test]
    fn the_echo_keeps_the_end_of_what_is_typed() {
        // #964: the pairs typed last are the ones a person checks.
        let typed = "0:1 2:3 3:5 5:6 6:7 7:3";
        assert_eq!(echo_text(typed, 40), typed, "a line that fits is whole");
        let shown = echo_text(typed, 16);
        assert_eq!(shown, "\u{2026}3:5 5:6 6:7 7:3");
        assert_eq!(str_cols(&shown), 16);
        assert_eq!(echo_text(typed, 1), "\u{2026}");
        assert_eq!(echo_text(typed, 0), "");
        // Wide characters are counted in columns.
        assert!(str_cols(&echo_text("ab\u{4e00}\u{4e00}\u{4e00}", 4)) <= 4);

        // The label leaves room to echo into: at 40x12 the combat prompt's
        // label filled the panel and nothing typed showed.
        let label = "  Block (blocker:attacker / enter=none)> ";
        for panel in [20, 30, 40, 60, 100] {
            let room = CliPlayer::prompt_room(panel, LINE_ECHO_ROOM);
            let shown = CliPlayer::clip_closed_or_cut(label, room);
            assert!(panel - str_cols(&shown) >= LINE_ECHO_ROOM.min(panel / 3),
                "{panel}: {shown:?} leaves {} columns", panel - str_cols(&shown));
        }
        assert_eq!(CliPlayer::prompt_room(100, LINE_ECHO_ROOM), 94);
        // A full-screen page's footer ends short of the echo's bound: the
        // deck browser's paged footer left a 69-column terminal none.
        for w in [40, 69, 70, 80, 100, 150] {
            for f in [DECK_PAGED_FOOTER, VIEWER_PAGED_FOOTER, DETAIL_FOOTER] {
                let rows = CliPlayer::input_footer_rows(f, w);
                let last = rows.last().unwrap();
                let cap = CliPlayer::echo_cap_at(w, u16::try_from(str_cols(last)).unwrap());
                assert!(cap + 1 >= LINE_ECHO_ROOM, "{w}: {last:?} leaves the echo {cap}");
                assert!(rows.iter().all(|r| str_cols(r) < w), "{w}: {rows:?}");
            }
        }
        // At 100 columns the middle panel is 58: the X hint (51) still fits
        // whole beside its answer.
        let x = "  X (0-5, c = cancel the activation, or concede) = ";
        assert_eq!(CliPlayer::clip_closed_or_cut(x, CliPlayer::prompt_room(CliPlayer::middle_panel_width_at(100), LINE_ECHO_ROOM)), x);
    }

    // Issue #109: echo and filter displays clip by display COLUMNS, so a
    // wide-character (CJK) filter can't take twice its char count in cells
    // and wrap over neighbouring panels.
    #[test]
    fn clipping_counts_display_columns_not_chars() {
        assert_eq!(col_width('a'), 1);
        assert_eq!(col_width('稲'), 2);
        // 5 wide chars = 10 columns; a 7-column clip keeps only 3 chars (6 cols).
        assert_eq!(clip_cols("稲妻稲妻稲", 7), "稲妻稲");
        assert_eq!(str_cols("稲妻稲"), 6);
        // ASCII behaves like a char clip.
        assert_eq!(clip_cols("abcdef", 4), "abcd");
        assert_eq!(clip_cols("abc", 10), "abc");
        assert_eq!(clip_cols("", 5), "");
    }

    // Issues #101/#102: the info views clamp to the terminal height and
    // page instead of silently truncating (l) or scrolling off the top
    // (g/e/d). The window is now the menu's own line-based pager rather
    // than a second copy of the arithmetic, so what is pinned here is what
    // the viewers ask it for.
    #[test]
    fn the_viewer_window_clamps_and_pages() {
        let flat = |n: usize| vec![1usize; n];
        // 1086 log entries on a 50-row terminal: 46 rows of budget, 46
        // single-row entries visible.
        assert_eq!(CliPlayer::viewer_avail(50, 4), 46);
        let (start, shown, paged) = CliPlayer::menu_page_lines(&flat(1086), 46, 0, 0);
        assert_eq!((start, shown, paged), (0, 46, true));
        // An offset past the end clamps rather than panicking.
        let (s2, shown2, _) = CliPlayer::menu_page_lines(&flat(1086), 46, 5000, 0);
        assert_eq!(s2, 1085);
        assert_eq!(shown2, 1);
        // Shorter than a page: everything visible, no paging offered.
        assert_eq!(CliPlayer::menu_page_lines(&flat(10), 20, 0, 0), (0, 10, false));
        // Degenerate terminal heights never yield a zero budget.
        assert_eq!(CliPlayer::viewer_avail(3, 4), 1);
        assert_eq!(CliPlayer::viewer_avail(0, 4), 1);
        // Empty list stays empty without panicking.
        assert_eq!(CliPlayer::menu_page_lines(&flat(0), 20, 0, 0), (0, 0, false));
    }

    /// Issue #354: opening the log at the end shows the last WINDOW, not the
    /// last page index — whose page holds `len % page_size` entries, so a
    /// 44-entry log on a 45-row terminal opened with three lines and 39 blank
    /// rows, and the taller the terminal the worse the remainder.
    #[test]
    fn a_viewer_opened_at_the_end_shows_a_full_last_screen() {
        let flat = |n: usize| vec![1usize; n];
        // 120x45: 41 rows of budget over 44 entries.
        let avail = CliPlayer::viewer_avail(45, 4);
        assert_eq!(avail, 41);
        let open = CliPlayer::prev_menu_offset_lines(&flat(44), avail, 0, 0);
        let (start, shown, _) = CliPlayer::menu_page_lines(&flat(44), avail, open, 0);
        assert_eq!((start, start + shown), (3, 44),
            "showing 4-44 of 44, not 42-44");
        assert_eq!(shown, avail, "a full screen, not a remainder");

        // 80x24 over the same log: showing 25-44 of 44.
        let avail = CliPlayer::viewer_avail(24, 4);
        let open = CliPlayer::prev_menu_offset_lines(&flat(44), avail, 0, 0);
        let (start, shown, _) = CliPlayer::menu_page_lines(&flat(44), avail, open, 0);
        assert_eq!((start, start + shown), (24, 44));

        // The pathological case from the issue: len ≡ 1 (mod page_size)
        // used to open on one entry of 41 with nineteen blank rows.
        let open = CliPlayer::prev_menu_offset_lines(&flat(41), avail, 0, 0);
        let (start, shown, _) = CliPlayer::menu_page_lines(&flat(41), avail, open, 0);
        assert_eq!((start, shown), (21, 20));

        // A log shorter than the window opens at the top, whole.
        let open = CliPlayer::prev_menu_offset_lines(&flat(5), avail, 0, 0);
        assert_eq!(open, 0);
        // And an empty one does not panic.
        assert_eq!(CliPlayer::prev_menu_offset_lines(&flat(0), avail, 0, 0), 0);
    }

    /// Issue #364: the `i` inspector is a paged viewer like the other seven,
    /// so a board taller than the pane clamps and says so instead of letting
    /// the terminal throw away the top.
    ///
    /// The rows the terminal kept were the ones printed last — the
    /// opponent's — so on the page whose whole purpose is inspecting the
    /// board, your own half was the half that vanished.
    #[test]
    fn the_inspector_pages_its_board_and_keeps_its_indices() {
        let mut v = view(Step::PrecombatMain, 45, true);
        // Six of yours and five of the opponent's: 11 permanents, 14 rows.
        for i in 0..6 {
            v.battlefield.push(creature(100 + i, "Unruly Mob", 0));
        }
        for i in 0..5 {
            v.battlefield.push(creature(200 + i, "Rolling Temblor", 1));
        }
        let perms = CliPlayer::inspect_permanents(&v);
        assert_eq!(perms.len(), 11);
        assert!(perms[..6].iter().all(|p| p.controller == PlayerId(0)), "yours first");
        assert!(perms[6..].iter().all(|p| p.controller == PlayerId(1)));

        let rows = CliPlayer::inspect_rows(&v);
        assert_eq!(rows.len(), 14, "two headings, a blank, and 11 permanents");
        assert_eq!(rows[0].1, " Your permanents:");
        assert_eq!(rows[7].1, "", "a blank between the sections");
        assert_eq!(rows[8].1, " Opponent's permanents:");
        // Every permanent is numbered by its place in `inspect_permanents`,
        // which is the index the detail page takes — so the number means the
        // same thing whichever page is showing.
        for (i, _) in perms.iter().enumerate() {
            let want = format!("  {i:>2}: ");
            assert!(rows.iter().any(|(_, t)| t.starts_with(&want)),
                "permanent {i} is numbered {want:?}: {rows:?}");
        }

        // At 40x12 the board does not fit, so it pages rather than scrolling.
        let heights: Vec<usize> = rows.iter()
            .map(|(_, t)| CliPlayer::pager_rows(t, 40).len())
            .collect();
        let avail = CliPlayer::viewer_avail(12, 5);
        let (start, shown, paged) = CliPlayer::menu_page_lines(&heights, avail, 0, 0);
        assert!(paged, "14 rows do not fit {avail}");
        assert_eq!(start, 0, "and it opens at the top, where your own half is");
        assert!(heights[..shown].iter().sum::<usize>() <= avail);

        // Paging forward reaches the last row, and back returns to the top:
        // nothing is unreachable.
        let mut offset = 0;
        let mut guard = 0;
        loop {
            let (s, n, _) = CliPlayer::menu_page_lines(&heights, avail, offset, 0);
            if s + n >= rows.len() { break; }
            offset = s + n;
            guard += 1;
            assert!(guard < 20, "paging terminates");
        }
        assert_eq!(CliPlayer::prev_menu_offset_lines(&heights, avail, offset, 0), 0,
            "p from the second page comes back to the top");

        // A board that fits needs no pager at all.
        let small = view(Step::PrecombatMain, 1, true);
        let rows = CliPlayer::inspect_rows(&small);
        let heights: Vec<usize> = rows.iter()
            .map(|(_, t)| CliPlayer::pager_rows(t, 80).len())
            .collect();
        let (_, _, paged) = CliPlayer::menu_page_lines(&heights, CliPlayer::viewer_avail(24, 5), 0, 0);
        assert!(!paged, "an empty board is three rows");
    }

    /// Issue #365: a viewer page is measured in the rows its entries take
    /// once the terminal wraps them, so the page cannot be taller than the
    /// window and scroll its own "showing X-Y of Z" heading away.
    #[test]
    fn a_viewer_page_counts_wrapped_rows_not_entries() {
        // A line is as many rows as the pager wraps it into (#963), one
        // column short of the edge, and never zero.
        assert_eq!(CliPlayer::pager_rows("", 34).len(), 1);
        assert_eq!(CliPlayer::pager_rows(&"x".repeat(33), 34).len(), 1);
        assert_eq!(CliPlayer::pager_rows(&"x".repeat(34), 34).len(), 2);
        assert_eq!(CliPlayer::pager_rows("p0 declared attackers: Unruly Mob, Unruly Mob, Unruly Mob", 30).len(), 3);
        // A zero width (no terminal) still counts rows, not a division by
        // zero.
        assert!(!CliPlayer::pager_rows("Unruly Mob", 0).is_empty());

        // The `l` case: sixteen entries, half of them two rows tall, in the
        // 16 rows a 20-row pane gives. Counted as entries all sixteen were
        // drawn — 24 rows into a 16-row window, so the heading and the first
        // entries scrolled off.
        let heights: Vec<usize> = (0..16).map(|i| if i % 2 == 0 { 2 } else { 1 }).collect();
        let avail = CliPlayer::viewer_avail(20, 4);
        assert_eq!(avail, 16);
        assert_eq!(heights.iter().sum::<usize>(), 24, "taller than the window");
        let (start, shown, paged) = CliPlayer::menu_page_lines(&heights, avail, 0, 0);
        assert!(paged, "and so it pages");
        assert!(heights[start..start + shown].iter().sum::<usize>() <= avail,
            "the page fits the window: {shown} entries");

        // The `d` case: fourteen deck entries at 34 columns, four of which
        // wrap. The count fits a 20-row pane, so the browser offered no
        // n/p — but the rows did not fit, and those entries were
        // unreachable. Measured in rows it pages, so they are reachable.
        let deck: Vec<usize> = (0..14).map(|i| if i < 4 { 2 } else { 1 }).collect();
        assert_eq!(deck.len(), 14, "fits a 16-row window when counted as entries");
        assert_eq!(deck.iter().sum::<usize>(), 18, "but is 18 rows");
        let (_, shown, paged) = CliPlayer::menu_page_lines(&deck, avail, 0, 0);
        assert!(paged, "so n/p are offered");
        assert!(shown < 14, "and the page stops short of the whole list");

        // Paging forward then back returns to the top: every entry is
        // reachable, which is what #102 asked for.
        let (_, first, _) = CliPlayer::menu_page_lines(&deck, avail, 0, 0);
        let (s2, shown2, _) = CliPlayer::menu_page_lines(&deck, avail, first, 0);
        assert_eq!(s2 + shown2, 14, "the second page reaches the last entry");
        assert_eq!(CliPlayer::prev_menu_offset_lines(&deck, avail, s2, 0), 0,
            "and p comes back to the top");
    }

    // Issue #100: land targets carry the same (your)/(opp) marker as every
    // other permanent — without it, "Destroy target land" offered your own
    // and the opponent's Islands as byte-identical menu lines.
    #[test]
    fn land_labels_carry_the_controller_marker() {
        use mtg_engine::view::PermanentView;
        let land = |id: u64, controller: u8| PermanentView {
            object_id: ObjectId(id),
            card_id: mtg_engine::ids::CardId(0),
            name: "Island".into(),
            supertypes: vec![],
            card_types: vec![CardType::Land],
            controller: PlayerId(controller),
            owner: PlayerId(controller),
            tapped: false,
            power: None,
            toughness: None,
            effective_power: None,
            effective_toughness: None,
            damage_marked: 0,
            damaged_by: Vec::new(),
            attacked_this_turn: false,
            once_per_turn_used: false,
            regeneration_shields: 0,
            affected_by_summoning_sickness: false,
            attached_to: None,
            attached_to_player: None,
            keywords: vec![],
            colors: vec![],
            subtypes: vec![],
            printed_power: None,
            printed_toughness: None,
            star_pt: false,
            is_token: false,
            is_copy: false,
            protections: vec![],
            restrictions: vec![],
            granted_abilities: vec![],
            attacking: None,
            blocking: vec![],
            blocked_by: vec![],
            blocked: false,
            is_blocking: false,
            oracle_text: String::new(),
            counters: HashMap::new(),
            loyalty_abilities: vec![],
            mana_abilities: vec![],
            named_card: None,
        };
        let mut v = view(Step::PrecombatMain, 5, true);
        v.battlefield = vec![land(10, 0), land(11, 1)];
        let yours = CliPlayer::perm_name(&v, ObjectId(10));
        let theirs = CliPlayer::perm_name(&v, ObjectId(11));
        assert_eq!(yours, "Island (your)");
        assert_eq!(theirs, "Island (opp)");
        assert_ne!(yours, theirs, "identical lands must be distinguishable");
    }

    /// #981: the legend rule's two Lilianas were told apart by id alone,
    /// beside a battlefield pane that prints loyalty and no ids. A
    /// planeswalker row carries its loyalty and whether it has activated.
    #[test]
    fn a_planeswalker_row_says_its_loyalty_and_whether_it_activated() {
        let walker = |id: u64, loyalty: u32, used: bool| {
            let mut p = creature(id, "Liliana of the Veil", 0);
            p.power = None;
            p.toughness = None;
            p.effective_power = None;
            p.effective_toughness = None;
            p.card_types = vec![CardType::Planeswalker];
            p.counters.insert(mtg_engine::types::CounterType::Loyalty, loyalty);
            p.once_per_turn_used = used;
            p
        };
        let mut v = view(Step::PrecombatMain, 5, true);
        v.battlefield = vec![walker(2, 1, true), walker(3, 3, false)];
        assert_eq!(CliPlayer::perm_name(&v, ObjectId(2)),
            "Liliana of the Veil [1 loyalty, activated this turn] (your)");
        assert_eq!(CliPlayer::perm_name(&v, ObjectId(3)), "Liliana of the Veil [3 loyalty] (your)");
    }

    /// Exile is a public zone, and the one the name resolver did not look
    /// in. Runic Repetition is the only card in the pool whose targets live
    /// there, so the omission made it unplayable by sight: the menu row read
    /// "targeting obj#17", the chooser listed "0: obj#24 / 1: obj#25", and no
    /// pane anywhere shows object ids (issue #332).
    #[test]
    fn a_graveyard_target_row_says_whose_graveyard_it_is_in() {
        let card = |id: u64, owner: PlayerId| mtg_engine::view::CardView {
            object_id: ObjectId(id),
            card_id: mtg_engine::ids::CardId(0),
            name: "Mountain".into(),
            cost: None,
            supertypes: vec![],
            card_types: vec![CardType::Land],
            power: None,
            toughness: None,
            oracle_text: String::new(),
            owner,
            flashback_costs: vec![],
        };
        let mut v = view(Step::PrecombatMain, 5, true);
        v.graveyards = vec![(PlayerId(0), vec![card(12, PlayerId(0))]), (PlayerId(1), vec![card(64, PlayerId(1))])];
        let targets = [mtg_engine::actions::Target::Object(ObjectId(12)),
            mtg_engine::actions::Target::Object(ObjectId(64))];
        let rows: Vec<String> = CliPlayer::target_menu_labels(&v, &targets).into_iter().map(|l| l.text).collect();
        assert_eq!(rows, vec!["Mountain (your graveyard)", "Mountain (opp graveyard)"],
            "the graveyard pane prints no ids, so the row says which graveyard (#669)");
        let set: Vec<String> = CliPlayer::target_set_rows(&v, &targets).into_iter().map(|l| l.text).collect();
        assert_eq!(set, vec!["Mountain (your graveyard)", "Mountain (opp graveyard)"],
            "and so does a target-set screen's row");
    }

    #[test]
    fn a_card_in_exile_is_named_the_way_one_in_a_graveyard_is() {
        let card = |id: u64, name: &str| mtg_engine::view::CardView {
            object_id: ObjectId(id),
            card_id: mtg_engine::ids::CardId(0),
            name: name.into(),
            cost: None,
            supertypes: vec![],
            card_types: vec![CardType::Instant],
            power: None,
            toughness: None,
            oracle_text: String::new(),
            owner: PlayerId(0),
            flashback_costs: vec![],
        };
        let mut v = view(Step::PrecombatMain, 5, true);
        v.exile = vec![card(24, "Dream Twist"), card(25, "Think Twice")];
        v.graveyards = vec![(PlayerId(0), vec![card(30, "Armored Skaab")])];

        v.exile[1].owner = PlayerId(1);
        assert_eq!(CliPlayer::perm_name(&v, ObjectId(24)), "Dream Twist (your exile)");
        assert_eq!(CliPlayer::perm_name(&v, ObjectId(25)), "Think Twice (opp exile)",
            "and says whose exile, as the graveyard does (#828)");
        assert_eq!(CliPlayer::perm_name(&v, ObjectId(30)), "Armored Skaab (your graveyard)",
            "the zone next door, which already worked (and says whose, #669)");
        // An id in no visible zone still falls back, so the resolver has not
        // started inventing names.
        assert_eq!(CliPlayer::perm_name(&v, ObjectId(99)), format!("{}", ObjectId(99)));
    }

    /// A creature for the combat-list tests.
    fn creature(id: u64, name: &str, controller: u8) -> mtg_engine::view::PermanentView {
        mtg_engine::view::PermanentView {
            object_id: ObjectId(id),
            card_id: mtg_engine::ids::CardId(0),
            name: name.into(),
            supertypes: vec![],
            card_types: vec![CardType::Creature],
            controller: PlayerId(controller),
            owner: PlayerId(controller),
            tapped: false,
            power: Some(2),
            toughness: Some(2),
            effective_power: Some(2),
            effective_toughness: Some(2),
            damage_marked: 0,
            damaged_by: Vec::new(),
            attacked_this_turn: false,
            once_per_turn_used: false,
            regeneration_shields: 0,
            affected_by_summoning_sickness: false,
            attached_to: None,
            attached_to_player: None,
            keywords: vec![],
            colors: vec![],
            subtypes: vec![],
            printed_power: None,
            printed_toughness: None,
            star_pt: false,
            is_token: false,
            is_copy: false,
            protections: vec![],
            restrictions: vec![],
            granted_abilities: vec![],
            attacking: None,
            blocking: vec![],
            blocked_by: vec![],
            blocked: false,
            is_blocking: false,
            oracle_text: String::new(),
            counters: HashMap::new(),
            loyalty_abilities: vec![],
            mana_abilities: vec![],
            named_card: None,
        }
    }

    /// Issue #705: a LOG entry's continuation rows are wrapped once, at
    /// the indented width, so no row is a lone word that a second wrap
    /// split off. The entry is the one from the report, at the 39-column
    /// pane of the 200-column layout.
    #[test]
    fn a_log_entry_wraps_without_orphan_words() {
        let entry = "p0 activated ability on Olivia Voldaren (#101): {1}{R}: Deal 1 damage \
                     to another target creature, make it a Vampire, put a +1/+1 counter on Olivia";
        let rows = CliPlayer::wrap_log_entry(entry, 39);
        for row in &rows {
            assert!(str_cols(row) <= 39, "a row fits the pane: {row:?}");
        }
        for pair in rows.windows(2) {
            let next_word = pair[1].split_whitespace().next().unwrap_or("");
            assert!(str_cols(&pair[0]) + 1 + str_cols(next_word) > 39,
                "{:?} had room for {next_word:?}; rows: {rows:#?}", pair[0]);
        }
        let rejoined = rows.iter().map(|r| r.trim()).collect::<Vec<_>>().join(" ");
        assert_eq!(rejoined, entry, "nothing is lost or reordered");
    }

    /// Issue #696: the CARDS pane's header lines wrap at a space, so a
    /// mana cost, a P/T or a keyword is never cut in the middle.
    #[test]
    fn a_card_face_header_never_cuts_a_cost_or_a_pt() {
        let registry = mtg_engine::cards::CardRegistry::with_all_cards();
        for (name, width) in [("Liliana of the Veil", 22), ("Liliana of the Veil", 25),
                              ("Bitterheart Witch", 21), ("Angel of Flight Alabaster", 30),
                              ("Elite Inquisitor", 20)] {
            let id = registry.get_id_by_name(name).expect("in the pool");
            let data = registry.card_data(id).unwrap();
            let rows = CliPlayer::card_face_header(&data, false, "", width);
            for line in rows.iter().flatten() {
                assert!(str_cols(line) <= width, "{name} at {width}: {line:?} overflows");
                assert_eq!(line.matches('{').count(), line.matches('}').count(),
                    "{name} at {width}: a mana symbol is cut in {line:?}");
            }
            let cost = data.cost.as_ref().map(ToString::to_string).unwrap_or_default();
            assert!(rows[0].join(" ").ends_with(&cost), "{name} at {width}: the whole cost {cost} is shown: {:?}", rows[0]);
            if let (Some(p), Some(t)) = (data.power, data.toughness) {
                assert!(rows[1].join(" ").ends_with(&format!("{p}/{t}")),
                    "{name} at {width}: the whole P/T is shown: {:?}", rows[1]);
            }
            let keywords = data.keywords.len();
            let shown = rows[2].join(" ").matches(',').count() + usize::from(keywords > 0);
            assert_eq!(shown, keywords, "{name} at {width}: every keyword is shown: {:?}", rows[2]);
        }
    }

    /// Issue #699: a refusal notice takes the footer's blank row instead of
    /// a row of its own, so the page it is shown on keeps every entry, and
    /// a notice too long for the row is clipped to it.
    #[test]
    fn a_viewer_notice_does_not_change_the_page_size() {
        let hint = DECK_PAGED_FOOTER;
        let plain = CliPlayer::viewer_footer(None, hint, 80);
        let refused = CliPlayer::viewer_footer(Some("Already at the last page.".into()), hint, 80);
        assert_eq!(plain.lines().count(), refused.lines().count(),
            "the same rows with or without a notice: {plain:?} / {refused:?}");
        assert!(refused.contains("Already at the last page."));
        let long = "Invalid input 'xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx' \
                    — enter a number 0-6, or press enter to return".to_string();
        let clipped = CliPlayer::viewer_footer(Some(long), hint, 80);
        let first = clipped.lines().next().unwrap();
        // Cut in its middle, keeping what it says to do (#1020's review).
        assert!(str_cols(first) <= 79 && first.contains('\u{2026}') && first.ends_with("or press enter to return"), "{first:?}");
        assert_eq!(clipped.lines().count(), plain.lines().count());
    }

    /// Issue #698: the anchored prompt block reserves the rows its hint and
    /// paging marker really take. At the 100-column layout the hint wraps
    /// to two rows, and a reservation of one pushed the input row past the
    /// bottom, where the terminal clamped it onto the hint and erased it.
    #[test]
    fn the_prompt_block_reserves_its_wrapped_hint_and_marker() {
        let labels: Vec<MenuLabel> = ["Pass priority", "Play Mountain", "Cast Lightning Bolt"]
            .iter().map(|l| MenuLabel::plain((*l).to_string())).collect();
        for mid_w in [40, 58, 80, 160] {
            let hint_h = CliPlayer::wrap_indented(&CliPlayer::menu_hints(&labels, true), mid_w).len();
            let marker_h = CliPlayer::marker_lines(2, MENU_PAGE_KEYS, mid_w);
            let block = CliPlayer::prompt_block_min_rows(
                Some("MAIN PHASE 1"), None, Some(&labels), true, mid_w, 16, 0);
            // The rule, the options a 16-row pane keeps (two), the marker,
            // the hint, the input row.
            assert_eq!(block, 1 + 2 + marker_h + hint_h + 1,
                "at {mid_w} the hint is {hint_h} rows and the marker {marker_h}");
            if mid_w <= 58 {
                assert!(hint_h >= 2, "test premise: the hint wraps at {mid_w}");
            }
        }
    }

    /// Issue #997: `[a=all]` is offered only where marking every row is an
    /// answer, and the count line never reads "8 of 1 marked".
    #[test]
    fn a_capped_set_screen_offers_no_mark_all() {
        let rows: Vec<MenuLabel> = (0..8).map(|i| MenuLabel::plain(format!("Plains {i}"))).collect();
        let mut pick = SetPick { title: "DISCARD 1 CARD".into(), question: "Mark 1 of the 8 below.".into(),
            rows, min: 1, max: 1, cancel: None };
        assert!(!CliPlayer::set_takes_all(&pick));
        let how = CliPlayer::set_how_to(&pick);
        assert!(!how.contains("[a=all]") && how.contains("[n=clear]") && !how.contains("[n=none]"),
            "nothing marked is no answer here, so `n` clears (#1002): {how}");
        // "Up to 8 of 8" and "exactly 8" take every row, and say so.
        pick.min = 0;
        pick.max = 8;
        assert!(CliPlayer::set_takes_all(&pick));
        assert!(CliPlayer::set_how_to(&pick).contains("[a=all]"));
        assert!(CliPlayer::set_how_to(&pick).contains("[n=none]"), "with no minimum, none is an answer");
        pick.cancel = Some("cancel");
        assert!(CliPlayer::set_how_to(&pick).ends_with("[c=cancel]"));

        assert!(!CliPlayer::attack_prompt(true).contains("none"),
            "a forced attack offers no none: {}", CliPlayer::attack_prompt(true));
        assert!(CliPlayer::attack_prompt(false).contains("enter=none"));

        assert_eq!(CliPlayer::set_count_line(1, 1), "  1 of 1 marked");
        assert_eq!(CliPlayer::set_count_line(8, 1), "  8 marked \u{2014} 7 more than the 1 this takes");
    }

    /// Issue #962: the inspector's detail page wraps every line to the
    /// pane, and a page too short for it pages, keeping the name.
    #[test]
    fn the_detail_page_wraps_every_line_and_pages() {
        let mut wolf = creature(9, "Darkthicket Wolf", 0);
        wolf.once_per_turn_used = true;
        wolf.blocked = true;
        let mut v = view(Step::DeclareBlockers, 4, true);
        v.battlefield = vec![wolf.clone()];
        let page = |w: usize, h: usize, offset: usize| {
            let mut buf: Vec<u8> = Vec::new();
            let laid = CliPlayer::paint_permanent_detail(&mut buf, &v, &wolf, w, h, offset);
            (String::from_utf8_lossy(&buf).to_string(), laid)
        };
        let plain = |t: &str| -> Vec<String> {
            let mut out = String::new();
            let mut esc = false;
            for c in t.chars() {
                if c == '\u{1b}' { esc = true; continue; }
                if esc { if c.is_ascii_alphabetic() { esc = false; } continue; }
                out.push(c);
            }
            out.split("\r\n").map(str::to_string).collect()
        };
        // 30 columns: no line is left for the terminal to split.
        let (text, (_, end, n, _)) = page(30, 200, 0);
        assert_eq!(end, n, "a tall pane shows it whole");
        let lines = plain(&text);
        assert!(lines.iter().all(|l| str_cols(l) < 30), "{lines:#?}");
        assert!(lines.iter().any(|l| l.trim() == "Once-per-turn ability used"), "{lines:#?}");
        // 10 rows: the name heads every page, and n reaches the last line.
        let (text, (start, end, n, avail)) = page(120, 10, 0);
        assert_eq!(start, 0);
        assert!(end < n, "it pages: {end} of {n}");
        assert!(plain(&text)[0].starts_with(" Darkthicket Wolf (lines 1-"), "{text}");
        assert!(plain(&text).iter().any(|l| l.contains("Type:")));
        let mut offset = end;
        let mut last = String::new();
        while offset < n {
            let (text, (_, e, _, _)) = page(120, 10, offset);
            assert!(plain(&text)[0].starts_with(" Darkthicket Wolf"), "{text}");
            last = text;
            offset = e;
        }
        assert!(last.contains("enter=return"), "{last}");
        assert!(avail >= 1);

        // The deck browser's detail page is the same page: a double-faced
        // card at 30x12 wraps every line and pages, the name on each page.
        let registry = mtg_engine::cards::CardRegistry::with_all_cards();
        let id = registry.get_id_by_name("Garruk Relentless").expect("card in the pool");
        let data = registry.card_data(id).expect("card data");
        let back = registry.get(id).and_then(|b| b.back_face_data());
        let mut offset = 0;
        let mut pages = 0;
        loop {
            let mut buf: Vec<u8> = Vec::new();
            let (_, end, n, _) = CliPlayer::paint_card_detail(&mut buf, &data, back.as_ref(), 30, 12, offset);
            let lines = plain(&String::from_utf8_lossy(&buf));
            assert!(lines[0].starts_with(" Garruk Relentless"), "{lines:#?}");
            assert!(lines.iter().all(|l| str_cols(l) < 30), "{lines:#?}");
            assert!(lines.len() <= 12, "{lines:#?}");
            pages += 1;
            if end >= n { break; }
            offset = end;
        }
        assert!(pages > 1, "test premise: it pages at 30x12");
    }

    /// Issue #960: on a short, narrow pane the prompt block folds its hint
    /// rather than being anchored over the "You:" status line and the HAND
    /// rule. At 30x20 the hint wraps to five rows and the block to more
    /// than the 14 the frame's six kept rows leave.
    #[test]
    fn a_short_pane_folds_the_hint_before_covering_the_status_rows() {
        let labels: Vec<MenuLabel> = ["Pass priority", "Play land Mountain", "Cast Lightning Bolt",
            "Cast Kessig Wolf", "Activate Kessig Wolf", "Concede"]
            .iter().map(|l| MenuLabel::plain((*l).to_string())).collect();
        let (w, h) = (30, 20);
        let mid_w = CliPlayer::middle_panel_width_at(w);
        let msg = "MAIN PHASE 1: choose what to do with priority";
        let unfolded = CliPlayer::wrap_indented(&CliPlayer::menu_hints(&labels, false), mid_w).len();
        let title = CliPlayer::title_rows(Some(msg), None, mid_w);
        let list = CliPlayer::menu_list_reservation(&labels, mid_w, h);
        assert!(title + list + unfolded + 1 > h - FRAME_KEPT_ROWS,
            "test premise: the unfolded block ({title}+{list}+{unfolded}+1) covers the status rows");
        let block = CliPlayer::prompt_block_min_rows(Some(msg), None, Some(&labels), false, mid_w, h, 0);
        assert!(block <= h - FRAME_KEPT_ROWS, "block {block} leaves the frame its kept rows");
        // The rows it draws are the rows it measured, and the fold says so.
        let hint = CliPlayer::menu_hint_lines(&labels, false, title + list + 1, mid_w, h);
        assert_eq!(block, title + list + hint.len() + 1);
        assert!(hint.last().is_some_and(|l| l.ends_with('\u{2026}')), "{hint:?}");
        assert!(hint.iter().all(|l| str_cols(l) <= mid_w), "{hint:?}");
        assert!(hint[0].contains("[enter=pass]"), "the answering keys are kept first: {hint:?}");

        // A pane with room keeps the hint whole.
        assert_eq!(CliPlayer::menu_hint_lines(&labels, false, title + list + 1, mid_w, 60).len(), unfolded);
        // And a pane with no room at all still keeps one hint line.
        assert_eq!(CliPlayer::fit_hint(&viewer_hints('p'), mid_w, 8, 10).len(), 1);
    }

    /// Issue #961: a menu that fits whole in its floor is never paged, so
    /// the block reserves no rows for the "… showing" marker; the hand
    /// above it gets them instead.
    #[test]
    fn a_menu_that_fits_whole_reserves_no_page_marker() {
        let labels: Vec<MenuLabel> = ["Keep opening hand", "Mulligan"]
            .iter().map(|l| MenuLabel::plain((*l).to_string())).collect();
        for (mid_w, h) in [(58, 19), (80, 19), (40, 17), (160, 24)] {
            let hint_h = CliPlayer::wrap_indented(&CliPlayer::menu_hints(&labels, true), mid_w).len();
            let block = CliPlayer::prompt_block_min_rows(
                Some("MULLIGAN DECISION"), None, Some(&labels), true, mid_w, h, 0);
            // The rule, both options, the hint, the input row.
            assert_eq!(block, 1 + 2 + hint_h + 1, "at {mid_w}x{h}");
            // What that block leaves the list is the list: it is drawn
            // whole with no marker, and neither `p` nor an offset kept
            // from a smaller pane pages it into rows it does not have.
            let avail = block - 1 - hint_h - 1;
            let marker_h = CliPlayer::marker_lines(1, MENU_PAGE_KEYS, mid_w);
            assert_eq!(CliPlayer::prev_menu_offset_lines(&[1, 1], avail, 0, marker_h), 0, "p");
            for offset in [0, 1] {
                assert_eq!(CliPlayer::menu_page_lines(&[1, 1], avail, offset, marker_h), (0, 2, false),
                    "offset {offset} at {mid_w}x{h}");
            }
        }
        // The combat and set screens reserve the same way.
        assert_eq!(CliPlayer::list_reservation(&[1, 2], 3, 2), 3, "fits whole: no marker");
        assert_eq!(CliPlayer::list_reservation(&[1, 2, 1], 3, 2), 5, "pages: floor and marker");
    }

    /// Issue #776: a row is never broken inside a card name's own comma,
    /// wherever in the row the name comes.
    #[test]
    fn a_comma_name_late_in_a_row_is_not_split() {
        let row = "10: Garruk Relentless (your): 0: Deal 3 damage to target creature, it fights back targeting Mikaeus, the Lunarch 2/2 (your)";
        for width in 40..=130 {
            let lines = CliPlayer::wrap_row(row, width);
            for l in &lines {
                assert!(!l.ends_with("Mikaeus,"), "split at {width}: {lines:?}");
                assert!(str_cols(l) <= width, "fits at {width}: {lines:?}");
            }
            assert!(lines.iter().any(|l| l.contains("Mikaeus, the Lunarch")), "{lines:?}");
        }
        let sac = "3: Grimgrin, Corpse-Born 5/5 (your): Sacrifice another creature: Untap Grimgrin, +1/+1 counter, sacrificing Mikaeus, the Lunarch 1/1 (your)";
        for width in 40..=130 {
            let lines = CliPlayer::wrap_row(sac, width);
            // "Untap Grimgrin, +1/+1 counter" is the effect's own list.
            for name in ["Grimgrin, Corpse-Born", "Mikaeus, the Lunarch"] {
                assert!(lines.iter().any(|l| l.contains(name)), "{name} split at {width}: {lines:?}");
            }
        }
    }

    /// Issue #782: a frame cleared for a new screen stops the working
    /// indicator, and every full-screen clear in this file is that one.
    #[test]
    fn a_new_frame_stops_the_working_indicator() {
        start_working();
        let mut sink: Vec<u8> = Vec::new();
        clear_frame(&mut sink);
        assert!(WORKING.lock().unwrap().is_none(), "the frame stopped it");
        // The ordering screen and the card browser cleared the screen
        // themselves and never stopped it.
        let src = include_str!("cli.rs");
        let clears = src.matches(concat!("Clear(ClearType", "::All)")).count();
        assert_eq!(clears, 1, "one full-screen clear, in clear_frame");
    }

    /// Issue #775, the combat lists and the set screen: a list's floor is
    /// in lines, at least its tallest row.
    #[test]
    fn a_list_floor_in_lines_holds_its_tallest_row() {
        assert_eq!(CliPlayer::list_floor_lines(&[], 16), 0, "nothing to list");
        assert_eq!(CliPlayer::list_floor_lines(&[1, 1, 1], 16), 2, "an eighth of 16 rows");
        assert_eq!(CliPlayer::list_floor_lines(&[1, 3, 1], 8), 3, "the three-line row whole");
    }

    /// Issue #782: a line printed on stderr ends the working indicator
    /// first, as a frame does: the hot reload's rebuild printed under it.
    #[test]
    fn a_line_on_stderr_stops_the_working_indicator() {
        start_working();
        crate::stderr_line!("");
        assert!(WORKING.lock().unwrap().is_none(), "the line stopped it");
    }

    /// Issue #782, the thinking spinner: what stops the working indicator —
    /// a new frame, a stderr line — stops it too. A forfeit WARN printed
    /// under it while it kept painting.
    #[test]
    fn a_line_on_stderr_stops_the_thinking_spinner() {
        let running = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        *THINKING.lock().unwrap() = Some(running.clone());
        crate::stderr_line!("");
        assert!(!running.load(std::sync::atomic::Ordering::SeqCst), "the line stopped it");
    }

    /// Issue #777: the inspector shows a double-faced permanent's other face.
    #[test]
    fn the_inspector_shows_a_double_faced_permanents_other_face() {
        let registry = mtg_engine::cards::CardRegistry::with_all_cards();
        let id = registry.get_id_by_name("Garruk Relentless").expect("card in the pool");
        let mut v = view(Step::PrecombatMain, 4, true);
        let mut perm = creature(7, "Garruk Relentless", 0);
        perm.card_id = id;
        v.battlefield = vec![perm.clone()];
        let mut buf: Vec<u8> = Vec::new();
        CliPlayer::paint_permanent_detail(&mut buf, &v, &perm, 120, 200, 0);
        assert!(String::from_utf8_lossy(&buf).contains("Other face: Garruk, the Veil-Cursed"));
        // Transformed, the other face is the front.
        perm.name = "Garruk, the Veil-Cursed".into();
        let mut buf: Vec<u8> = Vec::new();
        CliPlayer::paint_permanent_detail(&mut buf, &v, &perm, 120, 200, 0);
        assert!(String::from_utf8_lossy(&buf).contains("Other face: Garruk Relentless"));
    }

    /// Issue #775: the block's floor holds the tallest option whole. One
    /// line for a page's one option put the input row over the hint's
    /// second line when that option wrapped.
    #[test]
    fn the_prompt_block_floor_holds_a_wrapped_option() {
        let mid_w = 60;
        let short: Vec<MenuLabel> = ["Pass priority", "Cast Doom Blade"]
            .iter().map(|l| MenuLabel::plain((*l).to_string())).collect();
        let mut long = short.clone();
        long.push(MenuLabel::plain("Cast Altar's Reap (sacrifice a creature, tap Swamp (your), Mountain (your))"));
        let rows = CliPlayer::wrap_menu_rows(&long, mid_w - 5);
        assert_eq!(rows[2].len(), 2, "test premise: the third option wraps at {mid_w}");
        let floor = |labels: &[MenuLabel]| {
            let hint_h = CliPlayer::wrap_indented(&CliPlayer::menu_hints(labels, true), mid_w).len();
            let marker_h = CliPlayer::marker_lines(labels.len() - 1, MENU_PAGE_KEYS, mid_w);
            // 15 rows: an eighth of the pane is one option, and the hint
            // has room not to fold (#960).
            CliPlayer::prompt_block_min_rows(Some("MAIN PHASE 1"), None, Some(labels), true, mid_w, 15, 0)
                - (1 + marker_h + hint_h + 1)
        };
        // A 15-row pane keeps one option; it is two lines when it wraps.
        assert_eq!(floor(&short), 1);
        assert_eq!(floor(&long), 2);
    }

    /// Issue #774: a side of the battlefield taller than its share is cut
    /// to it, keeps its lands line, and says how many permanents it hides.
    #[test]
    fn a_tall_side_is_cut_with_its_lands_and_a_count() {
        let line = |n| BfRow::Line(None, "x".into(), n);
        // The player's side: creatures, then the lands line last.
        let mine = vec![line(1), line(2), line(1), line(1), BfRow::Lands(6)];
        assert_eq!(CliPlayer::board_cut(&mine, 5).0.len(), 5, "fits whole");
        let (plan, hidden) = CliPlayer::board_cut(&mine, 3);
        assert_eq!(plan, vec![Some(0), None, Some(4)], "a creature, the marker, the lands");
        assert_eq!(hidden, 4, "2x + 1 + 1 permanents behind the marker");
        // The opponent's side: lands first.
        let theirs = vec![BfRow::Lands(6), line(1), line(1), line(1)];
        let (plan, hidden) = CliPlayer::board_cut(&theirs, 3);
        assert_eq!(plan, vec![Some(0), Some(1), None]);
        assert_eq!(hidden, 2);
        // One row is the marker alone, standing for everything.
        assert_eq!(CliPlayer::board_cut(&theirs, 1), (vec![None], 9));
        assert_eq!(CliPlayer::board_cut(&theirs, 0), (vec![], 9));
        assert_eq!(CliPlayer::board_more_marker(1),
            "  \u{2026} 1 more permanent \u{2014} i to inspect them");
    }

    /// Issue #774: the rows above the prompt block are shared, so a tall
    /// side cannot take them all from the other side and the hand.
    #[test]
    fn the_board_rows_are_shared_between_the_sides_and_the_hand() {
        // The 80x24 repro: the opponent's 27 rows, the player's 4, a
        // 5-card hand, 9 rows between them.
        assert_eq!(CliPlayer::share_rows(&[27, 4, 5], 9), vec![3, 3, 3]);
        // A small want is met in full and the rest goes to the others.
        assert_eq!(CliPlayer::share_rows(&[27, 2, 5], 12), vec![5, 2, 5]);
        // Room for everything: everything.
        assert_eq!(CliPlayer::share_rows(&[3, 4, 5], 20), vec![3, 4, 5]);
        // Two tall sides split evenly.
        assert_eq!(CliPlayer::share_rows(&[30, 30, 1], 21), vec![10, 10, 1]);
        assert_eq!(CliPlayer::share_rows(&[30, 30, 1], 0), vec![0, 0, 0]);
    }

    /// Issue #960: on a short pane each side keeps the one row its
    /// "… N more permanents" marker needs, the opponent's first, before
    /// any side gets a second; a side given none vanished unmarked.
    #[test]
    fn a_short_pane_keeps_a_marker_row_for_each_side() {
        // 80x16 and 80x14 with a land a side and a 6-card hand.
        assert_eq!(CliPlayer::share_rows(&[1, 1, 6], 3), vec![1, 1, 1]);
        assert_eq!(CliPlayer::share_rows(&[1, 1, 6], 2), vec![1, 1, 0]);
        // 22 permanents a side.
        assert_eq!(CliPlayer::share_rows(&[8, 8, 11], 2), vec![1, 1, 0]);
        assert_eq!(CliPlayer::share_rows(&[8, 8, 11], 1), vec![1, 0, 0], "the opponent's side first");
        // The same budget does not grow: what a section is given adds up.
        for budget in 0..30 {
            let give = CliPlayer::share_rows(&[8, 3, 11], budget);
            assert_eq!(give.iter().sum::<usize>(), budget.min(22), "budget {budget}: {give:?}");
        }
        // An empty side asks for nothing and is given nothing.
        assert_eq!(CliPlayer::share_rows(&[0, 9, 4], 2), vec![0, 1, 1]);
        // A side given no row is counted on its status line instead.
        assert_eq!(CliPlayer::with_unshown("\u{25b8} You: 20hp  31lib", 2, 0),
            "\u{25b8} You (+2 permanents unshown): 20hp  31lib");
        assert_eq!(CliPlayer::with_unshown("  Opp: 20hp", 1, 0), "  Opp (+1 permanent unshown): 20hp");
        assert_eq!(CliPlayer::with_unshown("  Opp: 20hp", 1, 1), "  Opp: 20hp", "its marker row says it");
        assert_eq!(CliPlayer::with_unshown("  Opp: 20hp", 0, 0), "  Opp: 20hp", "nothing to count");
        // With a row for a side, its cut is the marker standing for it.
        let theirs = vec![BfRow::Lands(1)];
        assert_eq!(CliPlayer::board_cut(&theirs, 1), (vec![Some(0)], 0));
    }

    /// Issue #695: a hand that does not fit above the prompt block says
    /// how many cards are hidden; the mana row is given up before a card.
    #[test]
    fn a_hand_that_does_not_fit_says_how_much_is_hidden() {
        assert_eq!(CliPlayer::fit_hand(7, false, 9), (7, false), "room for all");
        assert_eq!(CliPlayer::fit_hand(7, true, 8), (7, true), "and the mana row");
        assert_eq!(CliPlayer::fit_hand(7, true, 7), (7, false), "the mana row goes first");
        // Four rows for seven cards: three cards and the marker row.
        let (shown, mana) = CliPlayer::fit_hand(7, false, 4);
        assert_eq!((shown, mana), (3, false));
        assert_eq!(CliPlayer::fit_hand(0, true, 1), (0, false), "an empty hand keeps its row");
        assert_eq!(CliPlayer::fit_hand(7, false, 0), (0, false));
    }

    /// Issue #697: a permanent with one of its abilities on the stack is
    /// one CARDS entry. The stack entry was keyed by its stack name,
    /// "Nephalia Drownyard ability", so the permanent's own name was not yet
    /// seen and the card was listed twice.
    #[test]
    fn a_permanent_whose_ability_is_on_the_stack_is_listed_once() {
        let registry = mtg_engine::cards::CardRegistry::with_all_cards();
        let drownyard = registry.get_id_by_name("Nephalia Drownyard").expect("in the pool");
        let mut v = view(Step::PrecombatMain, 5, true);
        let mut land = creature(8, "Nephalia Drownyard", 0);
        land.card_id = drownyard;
        land.card_types = vec![CardType::Land];
        v.battlefield = vec![land];
        v.stack = vec![mtg_engine::view::StackItemView {
            object_id: ObjectId(30),
            card_id: drownyard,
            name: "Nephalia Drownyard ability".to_string(),
            source_id: Some(ObjectId(8)),
            controller: PlayerId(0),
            targets: vec![Target::Player(PlayerId(1))],
            x_value: None,
            cost: None, supertypes: vec![], card_types: vec![],
            power: None, toughness: None, oracle_text: String::new(), resolving: false,
        }];
        let refs = CliPlayer::build_card_refs(&v, &registry, "");
        let named: Vec<&str> = refs.iter().map(|r| r.data.name.as_str()).collect();
        assert_eq!(named, vec!["Nephalia Drownyard"], "one entry for one card");
    }

    /// CR 701.20a, 712.4: a card of a hand Night Terrors has revealed was its
    /// name in the menu and nothing else: neither side of it could be read.
    /// The cards the question shows are listed first, and one of the seat's
    /// own hand where the hand has it.
    #[test]
    fn the_cards_a_question_shows_are_in_the_panel_from_both_sides() {
        let registry = mtg_engine::cards::CardRegistry::with_all_cards();
        let mut v = view(Step::PrecombatMain, 5, true);
        v.your_hand.clear();
        v.battlefield = vec![];
        let names = |v: &GameView, filter: &str| CliPlayer::build_card_refs(v, &registry, filter).iter()
            .map(|r| (r.data.name.clone(), r.other_face.as_ref().map(|f| f.name.clone()))).collect::<Vec<_>>();
        assert_eq!(names(&v, ""), vec![]);
        v.revealed_names.insert(ObjectId(31), "Bloodline Keeper".to_string());
        v.revealed_names.insert(ObjectId(30), "Moan of the Unhallowed".to_string());
        v.revealed_names.insert(ObjectId(32), "Swamp".to_string());
        let keeper = ("Bloodline Keeper".to_string(), Some("Lord of Lineage".to_string()));
        assert_eq!(names(&v, ""), vec![("Moan of the Unhallowed".to_string(), None), keeper.clone()]);
        assert_eq!(names(&v, "lineage"), vec![keeper], "and is found by the name of either");
    }

    /// Issue #766: the spell resolving now is on the stack, and its entry
    /// says it is resolving — the pane read "(empty)" over its question.
    #[test]
    fn the_resolving_spell_is_marked_on_the_stack() {
        let v = view(Step::PrecombatMain, 5, true);
        let mut item = mtg_engine::view::StackItemView {
            object_id: ObjectId(27), card_id: mtg_engine::ids::CardId(0),
            name: "Night Terrors".to_string(), source_id: Some(ObjectId(27)),
            controller: PlayerId(0), targets: vec![], x_value: None,
            cost: None, supertypes: vec![], card_types: vec![],
            power: None, toughness: None, oracle_text: String::new(), resolving: true,
        };
        assert_eq!(CliPlayer::stack_entry_headline(&v, &item), "Night Terrors (#27) (you) — resolving");
        item.resolving = false;
        assert_eq!(CliPlayer::stack_entry_headline(&v, &item), "Night Terrors (#27) (you)");
    }

    /// Issue #512: every numbered prompt drawn through `render_paged` runs
    /// its rows through `menu_row_texts`, which is how #136's rule — two
    /// rows that read the same and are not the same get the `(#id)` that
    /// tells them apart — reaches the screen. The marking screen that
    /// replaced the enumerated target menus took finished strings and
    /// printed them, so "choose up to two target creatures" over seven
    /// Avacyn's Pilgrims was seven identical rows: the indices were right,
    /// they were just unreadable, while the declare-attackers list beside
    /// it in the same game numbered the same objects with their ids.
    #[test]
    fn a_marking_screen_tells_two_identical_permanents_apart() {
        let mut v = view(Step::PrecombatMain, 9, true);
        let ids: Vec<ObjectId> = (25..32).map(ObjectId).collect();
        v.battlefield = ids.iter().enumerate()
            .map(|(i, id)| creature(id.0, "Avacyn's Pilgrim", u8::from(i < 5)))
            .map(|mut c| { c.power = Some(1); c.toughness = Some(1);
                           c.effective_power = Some(1); c.effective_toughness = Some(1); c })
            .collect();

        let targets: Vec<mtg_engine::actions::Target> = ids.iter()
            .map(|id| mtg_engine::actions::Target::Object(*id)).collect();
        let rows = CliPlayer::menu_row_texts(&CliPlayer::target_set_rows(&v, &targets));

        assert_eq!(rows.len(), 7);
        let distinct: std::collections::HashSet<&String> = rows.iter().collect();
        assert_eq!(distinct.len(), 7, "seven objects, seven rows that read the same: {rows:?}");
        for (id, row) in ids.iter().zip(&rows) {
            assert!(row.contains(&format!("(#{})", id.0)),
                "row for #{} does not name it: {row}", id.0);
            assert!(row.contains("Avacyn's Pilgrim"), "got {row}");
        }

        // The pile-division screen numbers permanents too, and #495 is the
        // other half of the same screen's identity problem.
        let piles = CliPlayer::menu_row_texts(&CliPlayer::pile_division_rows(&v, &ids));
        assert_eq!(piles.iter().collect::<std::collections::HashSet<_>>().len(), 7,
            "got {piles:?}");

        // A player target is already distinct and is left alone.
        let mixed = CliPlayer::menu_row_texts(&CliPlayer::target_set_rows(&v, &[
            mtg_engine::actions::Target::Player(PlayerId(0)),
            mtg_engine::actions::Target::Player(PlayerId(1)),
        ]));
        assert_eq!(mixed, vec!["You".to_string(), "Opponent".to_string()]);
    }

    /// The other half of #512's rule: what really is interchangeable stays
    /// alike. Two copies of one card in hand are the same choice, and ids
    /// on those rows would be noise (#54) — which is why the fix is to give
    /// the screen labels and let `menu_row_texts` decide, rather than to
    /// paste an id onto every row.
    #[test]
    fn two_copies_of_a_card_in_hand_are_still_one_row_twice() {
        let rows = CliPlayer::menu_row_texts(&[
            MenuLabel::plain("Forest"),
            MenuLabel::plain("Forest"),
            MenuLabel::plain("Avacyn's Pilgrim {G} 1/1"),
        ]);
        assert_eq!(rows, vec!["Forest".to_string(), "Forest".to_string(),
                              "Avacyn's Pilgrim {G} 1/1".to_string()]);
    }

    /// Issue #268: two same-named attackers that differ only in marked
    /// damage are the case where the block decision turns on the difference,
    /// and the list rendered them identically.
    #[test]
    fn a_combat_entry_shows_marked_damage_and_disambiguates() {
        let mut hurt = creature(63, "Crossway Vampire", 1);
        hurt.damage_marked = 1;
        let fresh = creature(64, "Crossway Vampire", 1);
        let mut v = view(Step::DeclareBlockers, 18, false);
        v.battlefield = vec![hurt, fresh];
        let ids = vec![ObjectId(63), ObjectId(64)];

        let a = CliPlayer::combat_entry(&v, ObjectId(63), &ids);
        let b = CliPlayer::combat_entry(&v, ObjectId(64), &ids);
        assert!(a.contains("(1d)"), "the damaged one says so: {a}");
        assert_ne!(a, b, "the defender must be able to tell them apart");
    }

    /// Issue #268/#136: two identical creatures with nothing to tell them
    /// apart get the object id, the way the target pickers already do.
    #[test]
    fn identical_combat_entries_fall_back_to_the_object_id() {
        let mut v = view(Step::DeclareBlockers, 18, false);
        v.battlefield = vec![creature(70, "Walking Corpse", 1), creature(71, "Walking Corpse", 1)];
        let ids = vec![ObjectId(70), ObjectId(71)];

        assert!(CliPlayer::combat_entry(&v, ObjectId(70), &ids).contains("(#70)"));
        assert!(CliPlayer::combat_entry(&v, ObjectId(71), &ids).contains("(#71)"));
    }

    /// Issue #219: an attacker aimed at a planeswalker rendered exactly like
    /// one aimed at the player, and the defender was asked to block blind.
    #[test]
    fn a_combat_entry_names_the_planeswalker_being_attacked() {
        let mut walker = creature(51, "Liliana of the Veil", 0);
        walker.card_types = vec![CardType::Planeswalker];
        walker.counters.insert(mtg_engine::types::CounterType::Loyalty, 4);
        let mut at_walker = creature(18, "Terror of Kruin Pass", 1);
        at_walker.attacking = Some(mtg_engine::view::AttackTarget::Planeswalker(ObjectId(51)));
        let mut at_player = creature(19, "Terror of Kruin Pass", 1);
        at_player.attacking = Some(mtg_engine::view::AttackTarget::Player(PlayerId(0)));
        let mut at_nothing = creature(20, "Terror of Kruin Pass", 1);
        at_nothing.attacking = Some(mtg_engine::view::AttackTarget::Nothing);
        let mut v = view(Step::DeclareBlockers, 25, false);
        v.battlefield = vec![walker, at_walker, at_player, at_nothing];
        let ids = vec![ObjectId(18), ObjectId(19), ObjectId(20)];

        let on_walker = CliPlayer::combat_entry(&v, ObjectId(18), &ids);
        let on_player = CliPlayer::combat_entry(&v, ObjectId(19), &ids);
        // CR 506.4c: the planeswalker it was sent at has left combat.
        assert!(CliPlayer::combat_entry(&v, ObjectId(20), &ids).contains(" -> nothing"));
        assert!(on_walker.contains("Liliana of the Veil [4 loyalty]"), "got {on_walker}");
        assert!(!on_player.contains("Liliana"), "got {on_player}");
    }

    /// Issue #504: the one live characteristic the panes did not carry was
    /// the one that changes what the player may legally do this turn. A
    /// Bonds of Faith on a non-Human removes the creature from the legal
    /// attacker and blocker sets, correctly and silently.
    /// #932: the detail page says what on the battlefield dealt a
    /// creature its damage this turn (Abattoir Ghoul's trigger reads it).
    #[test]
    fn the_detail_page_says_what_dealt_the_damage() {
        let ghoul = creature(6, "Abattoir Ghoul", 0);
        let mut crab = creature(44, "Fortress Crab", 1);
        crab.damage_marked = 3;
        crab.damaged_by = vec![ObjectId(6), ObjectId(90)];
        let mut v = view(Step::PostcombatMain, 7, true);
        v.battlefield = vec![ghoul, crab.clone()];
        let mut buf: Vec<u8> = Vec::new();
        CliPlayer::paint_permanent_detail(&mut buf, &v, &crab, 120, 200, 0);
        let text = String::from_utf8_lossy(&buf).to_string();
        assert!(text.contains("Damage marked: 3\r\n") && text.contains("Damaged this turn by: Abattoir Ghoul (#6)\r\n"), "{text}");
        // Regenerated: no damage marked, and the Ghoul still counts.
        let mut regenerated = crab.clone();
        regenerated.damage_marked = 0;
        let mut buf: Vec<u8> = Vec::new();
        CliPlayer::paint_permanent_detail(&mut buf, &v, &regenerated, 120, 200, 0);
        let text = String::from_utf8_lossy(&buf).to_string();
        assert!(!text.contains("Damage marked") && text.contains("Damaged this turn by: Abattoir Ghoul (#6)"), "{text}");
        // A source gone from the battlefield (a spell) is not named.
        crab.damaged_by = vec![ObjectId(90)];
        let mut buf: Vec<u8> = Vec::new();
        CliPlayer::paint_permanent_detail(&mut buf, &v, &crab, 120, 200, 0);
        assert!(!String::from_utf8_lossy(&buf).contains("Damaged this turn"));
        // A planeswalker records its sources too; no surface names them.
        let mut walker = creature(45, "Garruk Relentless", 0);
        walker.card_types = vec![CardType::Planeswalker];
        walker.damaged_by = vec![ObjectId(6)];
        let mut buf: Vec<u8> = Vec::new();
        CliPlayer::paint_permanent_detail(&mut buf, &v, &walker, 120, 200, 0);
        assert!(!String::from_utf8_lossy(&buf).contains("Damaged this turn"));
    }

    #[test]
    fn a_restriction_is_on_the_row_the_combat_list_and_the_detail_page() {
        let mut rider = creature(22, "Spectral Rider", 0);
        rider.keywords = vec![mtg_engine::types::Keyword::Intimidate];
        rider.restrictions = vec!["can't attack".into(), "can't block".into()];

        // The battlefield row: the keywords are the elastic part, and what
        // the creature may not do is in the tail that survives elision.
        let (_, elastic, flags) = CliPlayer::creature_row_parts(&rider, None);
        assert_eq!(elastic, " (intimidate)");
        assert_eq!(flags, " [can't attack, can't block]");

        // The combat list beside it.
        let mut v = view(Step::DeclareBlockers, 7, true);
        v.battlefield = vec![rider.clone()];
        let entry = CliPlayer::combat_entry(&v, ObjectId(22), &[ObjectId(22)]);
        assert!(entry.contains("can't attack"), "got {entry}");

        // And the page a player opens to ask what a permanent can do, which
        // is where the issue found it missing.
        let mut buf: Vec<u8> = Vec::new();
        CliPlayer::paint_permanent_detail(&mut buf, &v, &rider, 120, 200, 0);
        let text = String::from_utf8_lossy(&buf).to_string();
        assert!(text.contains("Restrictions: can't attack, can't block"),
            "the detail page is silent about it: {text}");
        assert!(text.contains("Keywords: Intimidate\r\n"),
            "and they are not keywords, so they are not on that line: {text}");

        // A creature under no such effect says nothing, on any of the three.
        let plain = creature(23, "Spectral Rider", 0);
        let (_, elastic, flags) = CliPlayer::creature_row_parts(&plain, None);
        assert!(!elastic.contains("can't"), "got {elastic}");
        assert!(!flags.contains("can't"), "got {flags}");
    }

    /// Issue #510: #504 put the restrictions at the end of the ability list,
    /// which is the elastic middle — behind "legendary", every keyword and
    /// every protection. So on the creatures most likely to carry keywords
    /// they were the first thing elided, and at 120x45, the width the house
    /// plays at, a Nightbird's Clutches on an Elite Inquisitor was invisible
    /// to the person at the keyboard while the LLM seat — which has no width
    /// budget — was told about it on every call.
    ///
    /// It is one turn old, it is on no card, and it decides whether the
    /// block about to be declared is legal. It belongs with the flags.
    #[test]
    fn a_restriction_survives_the_widths_a_person_actually_plays_at() {
        let mut marked = inquisitor(47);
        marked.restrictions = vec!["can't block this turn".into()];
        let parts = CliPlayer::creature_row_parts(&marked, None);

        // 120x45 is the house default: a battlefield pane of about 70.
        for max_w in [60usize, 70, 80, 100] {
            let row = CliPlayer::counted_row(2, &parts, max_w);
            assert!(str_cols(&row) <= max_w, "got {} cols: {row}", str_cols(&row));
            assert!(row.ends_with(" [can't block this turn]"),
                "elided at {max_w} columns: {row}");
            assert!(row.contains("Elite Inquisitor"), "got {row}");
        }

        // The ability list is still what gives way, and still says so.
        let wide = CliPlayer::counted_row(2, &parts, 70);
        assert!(wide.contains('…'), "got {wide}");
        assert!(wide.contains("first strike"), "the head of the list stays: {wide}");
    }

    /// Issue #328: the combat lists were emitted at their natural length
    /// while the battlefield rows beside them were already clamped (#244).
    /// An Elite Inquisitor's ability list is ~100 columns on its own, so its
    /// row ran through the pane's right border and overwrote the CARDS pane
    /// on exactly the line the defender reads to choose a block.
    ///
    /// Nothing gives way (#318): the row wraps under its index, every line
    /// fits the pane, and the note the caller paints in colour rides on the
    /// last line when it fits there and on a line of its own when it does
    /// not.
    #[test]
    fn a_combat_row_wraps_to_the_pane_it_is_drawn_in() {

        let mut inq = creature(90, "Elite Inquisitor", 0);
        inq.keywords = vec![mtg_engine::types::Keyword::FirstStrike,
                            mtg_engine::types::Keyword::Vigilance];
        inq.protections = vec!["protection from Vampires".into(),
                               "protection from Werewolves".into(),
                               "protection from Zombies".into()];
        let mut v = view(Step::DeclareBlockers, 7, true);
        v.battlefield = vec![inq];
        let ids = vec![ObjectId(90)];
        // 100 columns: the narrowest width at which the CARDS pane exists,
        // and the one the issue's capture was taken at.
        let panel = CliPlayer::middle_panel_width_at(100);

        let unclamped = CliPlayer::combat_entry(&v, ObjectId(90), &ids);
        assert!(unclamped.chars().count() > panel,
            "test precondition: the entry is wider than the pane ({} > {panel})",
            unclamped.chars().count());

        let prefix_w = str_cols("  0: ");
        let note = " (can block: 0)";
        let row = CliPlayer::combat_row_layout(&v, ObjectId(90), &ids, prefix_w, note, panel);
        assert!(row.lines.len() >= 2, "the entry wraps: {row:?}");
        for line in row.lines.iter().chain(&row.note_lines) {
            assert!(prefix_w + str_cols(line) <= panel,
                "every line fits the {panel}-column pane: {line:?}");
        }
        assert_eq!(row.text(), format!("{unclamped}{note}"), "nothing is cut");
        assert!(row.lines[0].starts_with("Elite Inquisitor"), "{row:?}");

        // A note that fits after the last line stays there; one that does
        // not gets a line of its own rather than pushing through the border.
        let short = CliPlayer::combat_row_layout(&v, ObjectId(90), &ids, prefix_w, "", panel);
        assert!(short.note_lines.is_empty() && short.note.is_empty());
        let wide_note = format!(" (can block: {})", (0..30).map(|i| i.to_string()).collect::<Vec<_>>().join(" "));
        let long = CliPlayer::combat_row_layout(&v, ObjectId(90), &ids, prefix_w, &wide_note, panel);
        assert!(!long.note_lines.is_empty(), "{long:?}");
        assert_eq!(long.height(), long.lines.len() + long.note_lines.len());
        assert_eq!(long.text(), format!("{unclamped}{wide_note}"));
    }

    /// The row keeps the tail a block decision cannot do without — which
    /// planeswalker an attacker is aimed at (CR 508.1b) and the id that
    /// tells two identical rows apart (#136) — and, now that nothing is
    /// cut, the ability list too.
    #[test]
    fn a_wrapped_combat_row_keeps_the_attack_target_and_the_id() {

        let mut walker = creature(51, "Liliana of the Veil", 0);
        walker.card_types = vec![CardType::Planeswalker];
        walker.counters.insert(mtg_engine::types::CounterType::Loyalty, 4);
        let long = |id: u64| {
            let mut c = creature(id, "Terror of Kruin Pass", 1);
            c.keywords = vec![mtg_engine::types::Keyword::FirstStrike,
                              mtg_engine::types::Keyword::Vigilance,
                              mtg_engine::types::Keyword::Trample];
            c.protections = vec!["protection from Vampires".into(),
                                 "protection from Werewolves".into()];
            c.attacking = Some(mtg_engine::view::AttackTarget::Planeswalker(ObjectId(51)));
            c
        };
        let mut v = view(Step::DeclareBlockers, 25, false);
        v.battlefield = vec![walker, long(18), long(19)];
        let ids = vec![ObjectId(18), ObjectId(19)];

        let panel = CliPlayer::middle_panel_width_at(100);
        let row = CliPlayer::combat_row_layout(&v, ObjectId(18), &ids, str_cols("  0: "), "", panel);
        let text = row.text();
        assert!(text.starts_with("Terror of Kruin Pass"), "the creature is named: {text}");
        assert!(text.ends_with("(#18)"),
            "and the id that tells the two apart is on the end: {text}");
        assert!(text.contains("Liliana of the Veil [4 loyalty]"),
            "so is the attack target, whole: {text}");
        assert!(text.contains("vigilance"), "and so is the ability list: {text}");
        for line in &row.lines {
            assert!(str_cols("  0: ") + str_cols(line) <= panel, "a line overflows: {line:?}");
        }
    }


    /// Issue #243: the keywords the block turns on are on the line the block
    /// is chosen from.
    #[test]
    fn a_combat_entry_carries_the_live_keywords() {
        let mut flier = creature(101, "Spirit", 1);
        flier.keywords = vec![mtg_engine::types::Keyword::Flying];
        let mut v = view(Step::DeclareBlockers, 7, false);
        v.battlefield = vec![flier];

        let entry = CliPlayer::combat_entry(&v, ObjectId(101), &[ObjectId(101)]);
        assert!(entry.contains("flying"), "got {entry}");
    }

    /// `[S]` says what the view says and nothing else.
    ///
    /// The pane used to decide for itself, and the decision — a creature,
    /// without haste (CR 302.6, issues #221 and #139) — was a helper here
    /// that the browser page and the LLM seat never learned (#604, #605).
    /// The engine answers it now, so what is left to check is that every
    /// pane prints the answer it was given rather than re-deriving one.
    #[test]
    fn the_sickness_mark_says_what_the_view_says() {
        for sick in [false, true] {
            let mut c = creature(30, "Fresh Thing", 0);
            c.affected_by_summoning_sickness = sick;
            // A raw "entered this turn" that the engine did not count as
            // sickness — a hasty attacker — must not bring the mark back.
            c.keywords = vec![mtg_engine::types::Keyword::Haste];
            let mut v = view(Step::PrecombatMain, 7, false);
            v.battlefield = vec![c.clone()];

            let inspector = CliPlayer::inspect_row(&c, 0, PlayerId(0));
            assert_eq!(inspector.contains("[S]"), sick, "inspector row, sick={sick}: {inspector}");

            let (_, mid, right) = CliPlayer::creature_row_parts(&c, None);
            let board = format!("{mid}{right}");
            assert_eq!(board.contains("[S]"), sick, "battlefield row, sick={sick}: {board}");
        }
    }

    /// Issue #270: the tap / sickness / damage flags are what the row is read
    /// for, so a long attachment list is what gets elided, not them.
    #[test]
    fn a_long_attachment_list_never_pushes_the_flags_off_the_row() {
        let row = CliPlayer::elide_middle(
            "Galvanic Juggernaut 8/7",
            " [equip 2x Silver-Inlaid Dagger, Butcher's Cleaver, Mask of Avacyn (opp)]",
            " [T] (3d)",
            60,
        );
        assert!(row.ends_with(" [T] (3d)"), "got {row}");
        assert!(row.contains('…'), "the attachment list is what shortens: {row}");
        assert!(row.chars().count() <= 60);
    }

    /// Issue #702: a restriction tail wider than the row is cut with an
    /// ellipsis and its bracket closed, not stopped mid-phrase.
    #[test]
    fn a_tail_wider_than_the_row_is_elided_and_closed() {
        let tail = " [attacks each combat if able, doesn't untap during its controller's untap step]";
        for budget in [40, 60, 75] {
            let row = CliPlayer::elide_middle("Galvanic Juggernaut 5/5", "", tail, budget);
            assert!(str_cols(&row) <= budget, "fits {budget}: {row:?}");
            assert!(row.ends_with("…]"), "says it was cut, and closes the bracket: {row:?}");
            assert!(row.starts_with("Galvanic Juggernaut 5/5 [attacks"), "{row:?}");
        }
    }

    /// Issue #781: an equipped Grimgrin's row at the widths a person plays
    /// at. The cut middle left "[e…" open with the tail's own "[" after it,
    /// and narrower than ~130 columns the Equipment and the P/T were gone,
    /// for a static restriction kept whole. Every bracket a row opens is
    /// closed, the name and P/T stay, and the Equipment is on the row.
    #[test]
    fn an_equipped_creature_keeps_its_name_its_size_and_its_equipment() {
        let mut g = creature(70, "Grimgrin, Corpse-Born", 0);
        g.power = Some(9); g.toughness = Some(7);
        g.effective_power = Some(9); g.effective_toughness = Some(7);
        g.restrictions = vec!["doesn't untap during its controller's untap step".into()];
        let equip = " [equip Demonmail Hauberk]".to_string();
        let parts = CliPlayer::creature_row_parts(&g, Some(&equip));
        let balanced = |row: &str| {
            let mut depth = 0i32;
            for ch in row.chars() {
                match ch { '[' => depth += 1, ']' => depth -= 1, _ => {} }
                if depth < 0 || depth > 1 { return false; }
            }
            depth == 0
        };
        for max_w in [48usize, 56, 64, 72, 80, 95, 110] {
            let row = CliPlayer::counted_row(1, &parts, max_w);
            assert!(str_cols(&row) <= max_w, "fits {max_w}: {row}");
            assert!(balanced(&row), "every bracket is closed, none nested, at {max_w}: {row}");
            assert!(row.contains("Grimgrin, Corpse-Born 9/7"), "name and size at {max_w}: {row}");
            assert!(row.contains("[equip"), "the Equipment is on the row at {max_w}: {row}");
            assert!(row.contains("[doesn't"), "and so is the restriction at {max_w}: {row}");
        }

        // A head that opens a parenthesis is cut closed too: two Grizzly
        // Bears told apart by id, one under a restriction.
        for budget in 30..=46 {
            let row = CliPlayer::elide_middle("Grizzly Bears 2/2 (#45)", "", " [can't block this turn]", budget);
            assert!(str_cols(&row) <= budget, "{row}");
            assert_eq!(row.matches('(').count(), row.matches(')').count(), "closed at {budget}: {row}");
        }

        // And the pane's header: the status closes its parenthesis, and the
        // pass-mode label is whole or absent, never "[AUTO-P".
        let status = " Turn 1 - Main Phase 1 | Opponent's turn (you are p1, on the draw)";
        for width in 40..=80 {
            let [s, l] = CliPlayer::header_runs(status, " [AUTO-PASS]", width);
            assert!(str_cols(&s) + str_cols(&l) <= width, "{s}{l}");
            assert_eq!(s.matches('(').count(), s.matches(')').count(), "closed at {width}: {s}");
            assert!(l.is_empty() || l == " [AUTO-PASS]", "whole or absent at {width}: {l}");
        }
    }

    /// #781's second review: the rest of the screen's cuts close what they
    /// open — the battlefield rule narrower than its label, a hand row
    /// through a mana cost — and a cut creature row's "… N more" counts the
    /// Equipment that rode on it.
    #[test]
    fn every_cut_on_the_screen_closes_what_it_opened_and_counts_what_it_hid() {
        let mut v = view(Step::PrecombatMain, 5, true);
        v.creature_died_this_turn = true;
        for width in 20..=50 {
            let rule = CliPlayer::battlefield_rule(&v, width);
            assert!(str_cols(&rule) <= width, "{rule}");
            assert_eq!(rule.matches('(').count(), rule.matches(')').count(), "closed at {width}: {rule}");
        }
        for room in 8..=31 {
            let row = CliPlayer::clip_closed_or_cut("  Moan of the Unhallowed {2}{B}", room);
            assert!(str_cols(&row) <= room, "{row}");
            assert_eq!(row.matches('{').count(), row.matches('}').count(), "no open mana symbol at {room}: {row}");
        }

        // A yes/no question keeps its hint and cuts the question (#963).
        for room in [20, 30, 50, 63] {
            for q in ["  Are you sure you want to concede? (y/n)> ",
                      "  Please answer y or n. Are you sure you want to concede? (y/n)> "] {
                let shown = CliPlayer::fit_yn_question(q, room);
                assert!(str_cols(&shown) <= room, "{shown:?} at {room}");
                assert!(shown.ends_with(" (y/n)> "), "the keys that answer it are kept at {room}: {shown:?}");
            }
        }
        assert_eq!(CliPlayer::fit_yn_question("  Are you sure you want to concede? (y/n)> ", 80),
            "  Are you sure you want to concede? (y/n)> ", "a question that fits is whole");

        // The prompt lines a person types after (#781's third review): the
        // concede reprompt at 80 columns, an X hint at 60.
        for (prompt, room) in [
            ("  Please answer y or n. Are you sure you want to concede? (y/n)> ", 63),
            ("  X (0-5, c = cancel the activation, or concede) = ", 47),
            ("  Amount 1-5 (Enter = 1, lethal; or concede)> ", 40),
        ] {
            let shown = CliPlayer::clip_closed_or_cut(prompt, room);
            assert!(str_cols(&shown) <= room, "{shown}");
            assert_eq!(shown.matches('(').count(), shown.matches(')').count(), "closed: {shown}");
        }

        let mut g = creature(70, "Grimgrin, Corpse-Born", 0);
        g.controller = v.you;
        let mut hauberk = creature(71, "Demonmail Hauberk", 0);
        hauberk.card_types = vec![CardType::Artifact];
        hauberk.power = None; hauberk.toughness = None;
        hauberk.effective_power = None; hauberk.effective_toughness = None;
        hauberk.attached_to = Some(g.object_id);
        hauberk.controller = v.you;
        let all = vec![g.clone(), hauberk.clone()];
        let side: Vec<&PermanentView> = all.iter().collect();
        let rows = CliPlayer::battlefield_rows(&side, Color::Green, 80, &all, true, v.you);
        let counted: usize = rows.iter().map(|r| match r { BfRow::Lands(n) | BfRow::Line(_, _, n) => *n }).sum();
        assert_eq!(counted, 2, "the creature's row stands for it and its Equipment");
    }

    /// An Elite Inquisitor: the pool's longest ability list, which is what
    /// forces elision at any width a person actually uses.
    fn inquisitor(id: u64) -> mtg_engine::view::PermanentView {
        let mut c = creature(id, "Elite Inquisitor", 0);
        c.keywords = vec![mtg_engine::types::Keyword::FirstStrike,
                          mtg_engine::types::Keyword::Vigilance];
        c.protections = vec!["protection from Vampires".into(),
                             "protection from Werewolves".into(),
                             "protection from Zombies".into()];
        c
    }

    /// A standalone Curse: the widest single permanent the pool can put on
    /// a battlefield row without any count prefix at all.
    fn curse(id: u64) -> mtg_engine::view::PermanentView {
        let mut e = creature(id, "Curse of the Pierced Heart", 0);
        e.card_types = vec![CardType::Enchantment];
        e.power = None;
        e.toughness = None;
        e.effective_power = None;
        e.effective_toughness = None;
        e.attached_to_player = Some(PlayerId(1));
        e
    }

    /// Issue #508: the two-space indent and the `Nx ` prefix are part of the
    /// row's width, and the fit guessed them at a flat four columns. A
    /// collapsed row therefore came out at `max_w + 1` (`max_w + 2` from ten
    /// up) and the print site cut it back with a bare `take` — no `…`, and
    /// what it cut was the tail #270 put there to be uncuttable:
    /// `2x Elite Inquisitor 2/2 (first… [S`.
    #[test]
    fn a_collapsed_row_pays_for_its_own_count_prefix() {
        let mut sick = inquisitor(40);
        sick.affected_by_summoning_sickness = true;
        let parts = CliPlayer::creature_row_parts(&sick, None);

        // The reported board: a 46-column terminal, so a 37-column pane.
        let row = CliPlayer::counted_row(2, &parts, 37);
        assert_eq!(str_cols(&row), 37, "the row spends its pane exactly: {row}");
        assert!(row.starts_with("  2x Elite Inquisitor"), "got {row}");
        // The cut middle closes what it opened (#781): "(first strike, …)".
        assert!(row.ends_with("…) [S]"), "the flag is whole, and the cut is marked: {row}");

        // And at every count and width, not just that one.
        for n in [1usize, 2, 3, 9, 10, 63] {
            for max_w in 20..=120 {
                let row = CliPlayer::counted_row(n, &parts, max_w);
                assert!(str_cols(&row) <= max_w,
                    "n={n} max_w={max_w} overran by {}: {row}", str_cols(&row) - max_w);
                assert!(row.ends_with(" [S]"),
                    "n={n} max_w={max_w} lost the flags: {row}");
            }
        }
    }

    /// Issues #244, #350, #351, #507: nothing this pane prints may be wider
    /// than the pane, because what overruns does not stop at the border —
    /// the terminal wraps it to column 0 of the next screen row, over the
    /// STACK/LOG pane and, at 32 columns, over the board separator itself.
    ///
    /// Each row kind used to fit itself, in four different places, and the
    /// enchantment and artifact rows did not fit at all. One builder now,
    /// swept over every width the pane can have.
    #[test]
    fn no_battlefield_row_is_ever_wider_than_its_pane() {
        let mut walker = creature(43, "Liliana of the Veil", 0);
        walker.card_types = vec![CardType::Planeswalker];
        walker.damage_marked = 3;
        walker.counters.insert(mtg_engine::types::CounterType::Loyalty, 4);
        let mut dagger = creature(44, "Silver-Inlaid Dagger", 0);
        dagger.card_types = vec![CardType::Artifact];
        dagger.tapped = true;

        let rows = [
            CliPlayer::creature_row_parts(&inquisitor(40), Some(&" [equip 2x Butcher's Cleaver]".to_string())),
            CliPlayer::enchantment_row_parts(&curse(41), PlayerId(0)),
            CliPlayer::artifact_row_parts(&dagger, PlayerId(0)),
            CliPlayer::planeswalker_row_parts(&walker, PlayerId(0)),
        ];
        for parts in &rows {
            for n in [1usize, 4, 12] {
                for max_w in 8..=200 {
                    let row = CliPlayer::counted_row(n, parts, max_w);
                    assert!(str_cols(&row) <= max_w,
                        "n={n} max_w={max_w} overran by {}: {row}",
                        str_cols(&row) - max_w);
                }
            }
        }
    }

    /// Issue #507, the half that is not just width: a Curse's identity is
    /// whom it enchants (CR 702.5d, #81) and a Nevermore's is the card it
    /// names (#130). Clipping the row's tail would have fitted the pane and
    /// silently dropped exactly those, so they are the part that survives
    /// and the name is what gives way.
    #[test]
    fn a_curse_that_does_not_fit_keeps_whom_it_enchants() {
        let parts = CliPlayer::enchantment_row_parts(&curse(41), PlayerId(0));
        // The reported board: a 60-column terminal, so a 47-column pane,
        // against a 48-column row.
        let row = CliPlayer::counted_row(1, &parts, 47);
        assert!(str_cols(&row) <= 47, "got {} cols: {row}", str_cols(&row));
        assert!(row.ends_with(" [enchanting opponent]"), "got {row}");
        assert!(row.contains('…'), "and the name says it was cut: {row}");

        // From the other seat it is the same row with the other host mark.
        let mine = CliPlayer::counted_row(1, &CliPlayer::enchantment_row_parts(&curse(41), PlayerId(1)), 47);
        assert!(mine.ends_with(" [enchanting you]"), "got {mine}");

        let mut nevermore = curse(42);
        nevermore.name = "Nevermore".into();
        nevermore.attached_to_player = None;
        nevermore.named_card = Some("Brimstone Volley".into());
        let named = CliPlayer::counted_row(1, &CliPlayer::enchantment_row_parts(&nevermore, PlayerId(0)), 32);
        assert_eq!(str_cols(&named), 32, "got {named}");
        assert!(named.ends_with(" [names: Brimstone Volley]"),
            "the named card is the permanent's identity, so the name gives way: {named}");
    }

    /// Issue #508's second half: rows were grouped by their *finished*
    /// string, so two permanents differing only where elision cut merged
    /// into one `Nx` row and the pane asserted they were identical.
    /// Grouping is on the unelided parts.
    #[test]
    fn two_permanents_that_differ_only_inside_the_elision_keep_their_rows() {
        let mut werewolves = inquisitor(45);
        werewolves.protections = vec!["protection from Vampires".into(),
                                      "protection from Werewolves".into()];
        let mut zombies = inquisitor(46);
        zombies.protections = vec!["protection from Vampires".into(),
                                   "protection from Zombies".into()];
        let a = CliPlayer::creature_row_parts(&werewolves, None);
        let b = CliPlayer::creature_row_parts(&zombies, None);

        // At this width the two render the same, which is what used to make
        // them one row.
        assert_eq!(CliPlayer::counted_row(1, &a, 50), CliPlayer::counted_row(1, &b, 50));
        assert_ne!(CliPlayer::counted_row(1, &a, 200), CliPlayer::counted_row(1, &b, 200));

        let grouped = CliPlayer::collapse_rows(vec![a.clone(), b.clone()]);
        assert_eq!(grouped.len(), 2, "two different permanents, two rows: {grouped:?}");
        assert_eq!(grouped[0].0, 1);

        // Two that really are identical still collapse.
        let same = CliPlayer::collapse_rows(vec![a.clone(), a.clone(), b]);
        assert_eq!(same.len(), 2);
        assert_eq!(same[0].0, 2);
    }

    /// Issue #557: a token copy was marked `[tok]` and a NON-token copy was
    /// marked nowhere at all. An Evil Twin clone and the creature it copied
    /// have the same name, the same P/T and different ability sets — the
    /// clone has one the original does not and can never transform
    /// (CR 701.27d) — so the two rows came out byte-identical and
    /// `collapse_rows` counted them as `2x`. #508 settled that this pane
    /// must not group rows that are not the same permanent; here the strings
    /// really were equal, which makes `2x` a false claim rather than a thin
    /// one.
    #[test]
    fn a_non_token_copy_is_marked_on_the_row_and_in_the_inspector() {
        let plain = creature(27, "Merciless Predator", 0);
        let mut clone = creature(31, "Merciless Predator", 0);
        clone.is_copy = true;
        let mut token = creature(81, "Merciless Predator", 0);
        token.is_token = true;
        token.is_copy = true;

        let (_, _, flags) = CliPlayer::creature_row_parts(&plain, None);
        assert!(!flags.contains("[copy]"), "a printed card is not a copy; got {flags}");

        let (_, _, flags) = CliPlayer::creature_row_parts(&clone, None);
        assert!(flags.contains(" [copy]"), "the clone says so on the row; got {flags}");
        assert!(CliPlayer::inspect_row(&clone, 9, PlayerId(0)).contains(" [copy]"),
            "and in the inspector: {}", CliPlayer::inspect_row(&clone, 9, PlayerId(0)));

        // `[tok]` already says it, and saying both is noise on a pane that
        // elides for width.
        let (_, _, flags) = CliPlayer::creature_row_parts(&token, None);
        assert!(flags.contains(" [tok]") && !flags.contains("[copy]"),
            "a token copy is marked once; got {flags}");
    }

    /// The consequence the mark exists for: the clone and the card it copied
    /// are two permanents, so they are two rows, and neither is counted into
    /// the other.
    #[test]
    fn a_clone_does_not_collapse_into_the_card_it_copied() {
        let plain = creature(27, "Merciless Predator", 0);
        let mut clone = creature(31, "Merciless Predator", 0);
        clone.is_copy = true;

        let a = CliPlayer::creature_row_parts(&plain, None);
        let b = CliPlayer::creature_row_parts(&clone, None);
        let grouped = CliPlayer::collapse_rows(vec![a, b]);
        assert_eq!(grouped.len(), 2,
            "a clone and its original are two permanents, not `2x` one: {grouped:?}");
        assert_eq!(grouped[0].0, 1);
    }

    /// Issue #556: the `i` list is the screen you type a number into to
    /// reach a detail page, and it was the one pane carrying neither the
    /// token marker nor the object id. Three same-named permanents were
    /// three byte-identical numbered rows, and the only way to learn which
    /// number was which was to open all three detail pages — which is where
    /// `ID: #N` had been all along. The target choosers and the ordering
    /// screen print the id, so they could name permanents this list could
    /// not point at.
    #[test]
    fn every_inspector_row_says_which_permanent_it_numbers() {
        let plain = creature(27, "Merciless Predator", 0);
        let mut clone = creature(31, "Merciless Predator", 0);
        clone.is_copy = true;
        let mut token = creature(81, "Merciless Predator", 0);
        token.is_token = true;

        let rows: Vec<String> = [&plain, &clone, &token].iter().enumerate()
            .map(|(i, p)| CliPlayer::inspect_row(p, i + 8, PlayerId(0)))
            .collect();

        for (perm, row) in [&plain, &clone, &token].iter().zip(&rows) {
            assert!(row.contains(&format!("(#{})", perm.object_id.0)),
                "the row that addresses a permanent says which one: {row}");
        }
        assert_eq!(rows.iter().collect::<std::collections::HashSet<_>>().len(), 3,
            "three permanents, three distinguishable rows: {rows:?}");
    }

    // Issue #39 guard: a land play breaks auto-pass on any turn, even the
    // press turn, whatever step the press happened at.
    #[test]
    fn land_play_always_breaks_pass() {
        let mode = CliPlayer::new_pass_mode(&view(Step::PrecombatMain, 6, true));
        let v = view(Step::PostcombatMain, 6, true);
        let l = pass_concede_plus(vec![Action::PlayLand { object_id: ObjectId(3) }]);
        assert_eq!(CliPlayer::should_break_pass(&v, &l, &mode), Some(BreakReason::LandPlay));
    }

    // ── #470: what a viewer row ends with ─────────────────────────

    /// Every byte position holding an LF that no CR precedes.
    ///
    /// A terminal with `OPOST`/`ONLCR` off — which is any terminal handed to
    /// the program already in raw mode, since crossterm's `disable_raw_mode`
    /// restores the termios it first snapshotted and that one is raw — moves
    /// the cursor DOWN on an LF and does not return it to column 0. So a
    /// page printed with bare LFs paints each row at the column the last one
    /// ended, walks diagonally off the right edge, and scrolls its own
    /// heading away (#470). A plain buffer is exactly that terminal: what is
    /// not in the bytes does not happen.
    fn bare_lfs(bytes: &[u8]) -> Vec<usize> {
        bytes.iter().enumerate()
            .filter(|&(i, &b)| b == b'\n' && (i == 0 || bytes[i - 1] != b'\r'))
            .map(|(i, _)| i)
            .collect()
    }

    fn assert_crlf(what: &str, bytes: &[u8]) {
        let bad = bare_lfs(bytes);
        assert!(bad.is_empty(),
            "{what}: {} row(s) end with a bare LF, at byte offsets {bad:?} of\n{}",
            bad.len(), String::from_utf8_lossy(bytes));
    }

    #[test]
    fn the_paged_viewers_end_every_row_with_crlf() {
        let lines = vec![
            InfoLine::Plain("p0 drew a card".to_string()),
            InfoLine::Bold(" Your graveyard (2):".to_string()),
            InfoLine::Dim("  (empty)".to_string()),
            InfoLine::Mana("Brimstone Volley {1}{R}{R}".to_string()),
        ];
        let mut buf: Vec<u8> = Vec::new();
        CliPlayer::paint_paged_page(
            &mut buf, " GAME LOG (showing 1-4 of 4)", &lines, VIEWER_PAGED_FOOTER, 80);
        let text = String::from_utf8_lossy(&buf).to_string();
        // The page really was painted — a test that asserts about nothing
        // passes on an empty buffer.
        assert!(text.contains("GAME LOG (showing 1-4 of 4)"), "heading missing from {text}");
        assert!(text.contains("p0 drew a card"), "entries missing from {text}");
        assert!(text.contains(VIEWER_PAGED_FOOTER), "footer missing from {text}");
        assert_crlf("show_paged_lines", &buf);
    }

    #[test]
    fn the_battlefield_inspector_ends_every_row_with_crlf() {
        let rows = vec![
            (true, " Your permanents:".to_string()),
            (false, "  0: Doomed Traveler 1/1".to_string()),
            (true, " Opponent's permanents:".to_string()),
            (false, "  1: Elite Inquisitor 2/2".to_string()),
        ];
        let mut buf: Vec<u8> = Vec::new();
        CliPlayer::paint_inspect_page(
            &mut buf, " INSPECT BATTLEFIELD", &rows, &format!("\n{DECK_PAGED_FOOTER}"), 80);
        let text = String::from_utf8_lossy(&buf).to_string();
        assert!(text.contains("INSPECT BATTLEFIELD"), "heading missing from {text}");
        assert!(text.contains("Elite Inquisitor 2/2"), "rows missing from {text}");
        assert_crlf("show_battlefield_inspector page", &buf);
    }

    #[test]
    fn the_inspector_detail_page_ends_every_row_with_crlf() {
        let mut v = view(Step::PrecombatMain, 4, true);
        let mut perm = creature(7, "Bloodcrazed Neonate", 0);
        perm.oracle_text = "Bloodcrazed Neonate attacks each combat if able.".to_string();
        perm.counters.insert(mtg_engine::types::CounterType::PlusOnePlusOne, 2);
        perm.attacking = Some(mtg_engine::view::AttackTarget::Player(PlayerId(1)));
        perm.tapped = true;
        perm.regeneration_shields = 1;
        v.battlefield = vec![perm.clone()];

        let mut buf: Vec<u8> = Vec::new();
        CliPlayer::paint_permanent_detail(&mut buf, &v, &perm, 120, 200, 0);
        let text = String::from_utf8_lossy(&buf).to_string();
        assert!(text.contains("Bloodcrazed Neonate"), "name missing from {text}");
        assert!(text.contains("Counters:"), "counters missing from {text}");
        assert!(text.contains("attacks each combat"), "oracle text missing from {text}");
        assert_crlf("show_battlefield_inspector detail", &buf);
    }

    /// Issue #725: an attacker whose blockers have all left combat is still
    /// blocked (CR 509.1h) and deals no combat damage; the row and the
    /// detail page say so instead of showing a plain attacker.
    #[test]
    fn an_attacker_whose_blockers_left_says_it_is_blocked() {
        let mut v = view(Step::DeclareBlockers, 4, true);
        let mut perm = creature(67, "Walking Corpse", 0);
        perm.attacking = Some(mtg_engine::view::AttackTarget::Player(PlayerId(1)));
        perm.blocked = true;
        v.battlefield = vec![perm.clone()];
        let (a, b, c) = CliPlayer::creature_row_parts(&perm, None);
        let row = format!("{a}{b}{c}");
        assert!(row.contains("[ATK, blocked]"), "{row}");
        let mut buf: Vec<u8> = Vec::new();
        CliPlayer::paint_permanent_detail(&mut buf, &v, &perm, 120, 200, 0);
        let text = String::from_utf8_lossy(&buf).to_string();
        assert!(text.contains("Blocked: its blockers have left combat"), "{text}");

        perm.blocked = false;
        let (a, b, c) = CliPlayer::creature_row_parts(&perm, None);
        let row = format!("{a}{b}{c}");
        assert!(!row.contains("blocked"), "an unblocked attacker is plain [ATK]: {row}");
    }

    /// Issue #983: a blocker whose attacker left combat is still a blocking
    /// creature (CR 510.1d) to the end of combat; its row keeps `[BLK]` and
    /// the detail page says it blocks nothing.
    #[test]
    fn a_blocker_whose_attacker_left_still_says_it_is_blocking() {
        let mut v = view(Step::CombatDamage, 4, true);
        let mut perm = creature(41, "Elite Inquisitor", 1);
        perm.is_blocking = true;
        v.battlefield = vec![perm.clone()];
        let (a, b, c) = CliPlayer::creature_row_parts(&perm, None);
        let row = format!("{a}{b}{c}");
        assert!(row.contains("[BLK]"), "{row}");
        let mut buf: Vec<u8> = Vec::new();
        CliPlayer::paint_permanent_detail(&mut buf, &v, &perm, 120, 200, 0);
        let text = String::from_utf8_lossy(&buf).to_string();
        assert!(text.contains("Blocking: nothing, its attacker has left combat"), "{text}");

        perm.is_blocking = false;
        let (a, b, c) = CliPlayer::creature_row_parts(&perm, None);
        let row = format!("{a}{b}{c}");
        assert!(!row.contains("BLK"), "a creature out of combat has no mark: {row}");
    }

    /// Issue #727: the detail page says what a Nevermore named, and that a
    /// copy is one — the two facts the board row carries in a tail the
    /// pane's edge can cut.
    #[test]
    fn the_detail_page_says_the_named_card_and_a_copy() {
        let mut v = view(Step::PrecombatMain, 4, true);
        let mut perm = creature(42, "Nevermore", 0);
        perm.card_types = vec![CardType::Enchantment];
        perm.named_card = Some("Brimstone Volley".into());
        v.battlefield = vec![perm.clone()];
        let mut buf: Vec<u8> = Vec::new();
        CliPlayer::paint_permanent_detail(&mut buf, &v, &perm, 120, 200, 0);
        let text = String::from_utf8_lossy(&buf).to_string();
        assert!(text.contains("Named card: Brimstone Volley"), "{text}");
        assert!(!text.contains("Copy:"), "{text}");

        let mut twin = creature(43, "Walking Corpse", 0);
        twin.is_copy = true;
        v.battlefield = vec![twin.clone()];
        let mut buf: Vec<u8> = Vec::new();
        CliPlayer::paint_permanent_detail(&mut buf, &v, &twin, 120, 200, 0);
        let text = String::from_utf8_lossy(&buf).to_string();
        assert!(text.contains("Copy: true"), "{text}");
        assert_crlf("permanent detail of a copy", &buf);
    }

    /// CR 707.9a: the page renders the permanent's ability set, not the
    /// copied card's printed text. An Evil Twin clone's granted destroy
    /// ability was in the action menu one keypress away and absent from the
    /// card text here, so the clone and the creature it copied — same name,
    /// same P/T, different abilities — presented identically (issue #501).
    #[test]
    fn the_detail_page_prints_an_ability_a_copy_effect_granted() {
        let mut v = view(Step::PrecombatMain, 4, true);
        let mut perm = creature(33, "Merciless Predator", 0);
        perm.oracle_text = "At the beginning of each upkeep, if a player cast two or more \
                            spells last turn, transform this creature.".to_string();
        v.battlefield = vec![perm.clone()];

        let mut buf: Vec<u8> = Vec::new();
        CliPlayer::paint_permanent_detail(&mut buf, &v, &perm, 120, 200, 0);
        let text = String::from_utf8_lossy(&buf).to_string();
        assert!(!text.contains("Destroy target creature"),
            "nothing granted, nothing printed: {text}");

        perm.granted_abilities = vec![
            "{U}{B}, {T}: Destroy target creature with the same name".into()];
        v.battlefield = vec![perm.clone()];
        let mut buf: Vec<u8> = Vec::new();
        CliPlayer::paint_permanent_detail(&mut buf, &v, &perm, 120, 200, 0);
        let text = String::from_utf8_lossy(&buf).to_string();
        // The text is wrapped to the terminal, so a phrase is looked for
        // with its line breaks read as spaces: at 100 columns (CI, no tty)
        // "transform this" ends a row.
        let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(flat.contains("{U}{B}, {T}: Destroy target creature with the same name"),
            "the granted ability is missing from {text}");
        assert!(flat.contains("transform this creature"),
            "and the copied card's own text is still there: {text}");
        assert!(text.contains("CR 707.9a"), "said to be a copy effect's: {text}");
        assert_crlf("permanent detail with a granted ability", &buf);
    }

    /// The rows a painted pager put on screen, escapes stripped, between
    /// its heading and its footer.
    fn painted_rows(buf: &[u8]) -> Vec<String> {
        let text = String::from_utf8_lossy(buf).to_string();
        let mut plain = String::new();
        let mut esc = false;
        for c in text.chars() {
            match (esc, c) {
                (false, '\u{1b}') => esc = true,
                (true, c) if c.is_ascii_alphabetic() => esc = false,
                (true, _) => {}
                (false, c) => plain.push(c),
            }
        }
        plain.split("\r\n").map(str::to_string).collect()
    }

    #[test]
    fn the_pagers_wrap_their_rows_at_a_word_not_at_the_terminal_edge() {
        // #963: at 30-40 columns the `d`, `l`, `g`, `e` and `s` pages left
        // long rows to the terminal, which broke them mid-token ("{1}{R" /
        // "}", "(" / "1lib)") and into column 0.
        let w = 30;
        // Every row fits, and the words painted are the source's words: a
        // row broken mid-token has two pieces where the source had one.
        let ok = |what: &str, rows: &[String], source: &str| {
            for r in rows {
                assert!(str_cols(r) < w, "{what}: {r:?} is wider than {w} columns: {rows:#?}");
            }
            let painted: Vec<&str> = rows.iter().flat_map(|r| r.split_whitespace()).collect();
            let want: Vec<&str> = source.split_whitespace().collect();
            assert_eq!(painted, want, "{what}: a word was split: {rows:#?}");
        };
        let lines = vec![
            InfoLine::Plain("p0 cast Brimstone Volley targeting Elite Inquisitor (#62)".to_string()),
            InfoLine::Mana("Brimstone Volley {2}{R} Instant (3 damage, 5 if morbid)".to_string()),
        ];
        let mut buf = Vec::new();
        let heading = " GAME LOG (showing 12-20 of 44)";
        CliPlayer::paint_paged_page(&mut buf, heading, &lines, VIEWER_PAGED_FOOTER, w);
        let rows = painted_rows(&buf);
        // The heading and the footer are wrapped too (#963's review).
        ok("log", &rows, &format!("{heading} {} {} {VIEWER_PAGED_FOOTER}",
            CliPlayer::info_line_text(&lines[0]), CliPlayer::info_line_text(&lines[1])));
        assert!(rows[0].starts_with(" GAME LOG") && rows[1].starts_with(' '), "{rows:#?}");
        let want: usize = lines.iter().map(|l| CliPlayer::pager_rows(&CliPlayer::info_line_text(l), w).len()).sum();
        let chrome = CliPlayer::pager_lines(heading, w) + 1 + CliPlayer::input_footer_rows(VIEWER_PAGED_FOOTER, w).len();
        assert_eq!(rows.len(), chrome + want, "the page is as tall as the layout measured it: {rows:#?}");

        let rows = vec![("   0:".to_string(), " 10x Doomed Traveler {W} 1/1 (3hand, 7lib)".to_string())];
        let mut buf = Vec::new();
        CliPlayer::paint_deck_page(&mut buf, " YOUR DECK", &rows, "", w);
        let painted = painted_rows(&buf);
        ok("deck", &painted, &format!("YOUR DECK {}{}", rows[0].0, rows[0].1));
        assert!(painted[2].starts_with("   0: 10x"), "{painted:#?}");
        assert!(painted[3].starts_with("   {W}"), "a continuation keeps the row's indent: {painted:#?}");

        let rows = vec![(false, "   3: Village Bell-Ringer 1/4 (tapped, attacking you)".to_string())];
        let mut buf = Vec::new();
        CliPlayer::paint_inspect_page(&mut buf, " INSPECT", &rows, "", w);
        let painted = painted_rows(&buf);
        ok("inspect", &painted, &format!("INSPECT {}", rows[0].1));
        assert!(painted[2].starts_with("   3: ") && painted[3].starts_with("   "), "{painted:#?}");
    }

    #[test]
    fn the_deck_browser_ends_every_row_with_crlf() {
        let rows = vec![
            ("  0:".to_string(), " 10x Doomed Traveler {W} 1/1 (3hand, 7lib)".to_string()),
            ("  1:".to_string(), " 20x Plains (4hand, 16lib)".to_string()),
        ];
        let mut buf: Vec<u8> = Vec::new();
        CliPlayer::paint_deck_page(
            &mut buf, " YOUR DECK (40 cards)", &rows, &format!("\n{DECK_PAGED_FOOTER}"), 80);
        let text = String::from_utf8_lossy(&buf).to_string();
        assert!(text.contains("YOUR DECK (40 cards)"), "heading missing from {text}");
        assert!(text.contains("Doomed Traveler"), "rows missing from {text}");
        assert_crlf("show_deck_browser page", &buf);

        // The card detail page behind a number, whose oracle text and
        // flashback rows are printed the same way.
        let registry = mtg_engine::cards::CardRegistry::with_all_cards();
        let id = registry.get_id_by_name("Brimstone Volley").expect("card in the pool");
        let data = registry.card_data(id).expect("card data");
        let mut detail: Vec<u8> = Vec::new();
        CliPlayer::paint_card_detail(&mut detail, &data, None, 100, 200, 0);
        let text = String::from_utf8_lossy(&detail).to_string();
        assert!(text.contains("Brimstone Volley"), "name missing from {text}");
        assert_crlf("show_deck_browser detail", &detail);
    }

    /// Issue #777: the detail pages wrap oracle text under its indent, every
    /// paragraph, and the deck page shows a double-faced card's back.
    #[test]
    fn detail_pages_wrap_oracle_text_and_show_the_back_face() {
        let registry = mtg_engine::cards::CardRegistry::with_all_cards();
        let id = registry.get_id_by_name("Grimgrin, Corpse-Born").expect("card in the pool");
        let data = registry.card_data(id).expect("card data");
        for line in CliPlayer::oracle_lines(&data.oracle_text, 80) {
            assert!(str_cols(&line) < 80, "fits: {line:?}");
            assert!(line.starts_with("  "), "indented: {line:?}");
        }
        assert!(CliPlayer::oracle_lines(&data.oracle_text, 80).len() > data.oracle_text.lines().count(),
            "test premise: a paragraph wraps at 80");

        let id = registry.get_id_by_name("Garruk Relentless").expect("card in the pool");
        let data = registry.card_data(id).expect("card data");
        let back = registry.get(id).and_then(|b| b.back_face_data());
        let mut detail: Vec<u8> = Vec::new();
        CliPlayer::paint_card_detail(&mut detail, &data, back.as_ref(), 80, 200, 0);
        let text = String::from_utf8_lossy(&detail).to_string();
        assert!(text.contains("Back face: Garruk, the Veil-Cursed"), "{text}");
        for line in text.lines() {
            let plain: String = line.split('\u{1b}').enumerate()
                .map(|(i, part)| if i == 0 { part } else { part.split_once('m').map_or("", |(_, t)| t) })
                .collect();
            assert!(str_cols(plain.trim_end_matches('\r')) < 80, "fits at 80: {plain:?}");
        }
    }

    #[test]
    fn the_crlf_writer_adds_one_carriage_return_and_only_one() {
        fn through(chunks: &[&str]) -> String {
            let mut sink: Vec<u8> = Vec::new();
            {
                let mut w = CrlfWriter::new(&mut sink);
                for c in chunks {
                    w.write_all(c.as_bytes()).unwrap();
                }
            }
            String::from_utf8(sink).unwrap()
        }
        assert_eq!(through(&["a\nb\n"]), "a\r\nb\r\n");
        // A row that already carries its own CR is left alone, so this is
        // safe to put under the screens that write "\r\n" themselves.
        assert_eq!(through(&["a\r\nb\r\n"]), "a\r\nb\r\n");
        assert_eq!(through(&["\n\n"]), "\r\n\r\n");
        // A CRLF split across two writes is still one CR: `execute!` emits a
        // row in several calls, so the state has to carry across them.
        assert_eq!(through(&["a\r", "\nb"]), "a\r\nb");
        assert_eq!(through(&["a", "\nb"]), "a\r\nb");
        // An empty write does not forget what the last byte was.
        assert_eq!(through(&["a\r", "", "\nb"]), "a\r\nb");
        assert_eq!(through(&["no newline at all"]), "no newline at all");
    }

    // ── #471: a menu row is an ability, not a way of filling it ──────

    /// The engine's enumeration for one equip-and-sacrifice ability on a
    /// board of `n` creatures: one action per (target, sacrifice) pair, plus
    /// the collapsed `ActivatableAbility` it also publishes.
    fn hauberk_legal(n: u64) -> LegalActions {
        let hauberk = ObjectId(100);
        let mut actions = vec![Action::PassPriority];
        let mut combos = Vec::new();
        for target in 0..n {
            for sac in 0..n {
                actions.push(Action::ActivateAbility {
                    object_id: hauberk,
                    ability_index: 0,
                    targets: vec![Target::Object(ObjectId(target))],
                    tap_plan: vec![],
                    sacrifice: Some(ObjectId(sac)),
                    x_value: None,
                    source_card_id: None,
                });
                combos.push(mtg_engine::actions::ActivatableAbilityOption {
                    targets: vec![Target::Object(ObjectId(target))],
                    sacrifice: Some(ObjectId(sac)),
                });
            }
        }
        actions.push(Action::Concede);
        let mut legal = legal(actions);
        legal.activatable_abilities = vec![mtg_engine::actions::ActivatableAbility {
            object_id: hauberk,
            ability_index: 0,
            source_card_id: None,
            name: "Demonmail Hauberk".to_string(),
            description: "Equip—Sacrifice a creature".to_string(),
            target_options: (0..n).map(|t| Target::Object(ObjectId(t))).collect(),
            tap_plan: vec![],
            sorcery_speed: false,
            option_combos: combos,
        }];
        legal
    }

    /// Issue #471: no question grows faster than the board. The engine
    /// enumerates one `ActivateAbility` per (target, sacrifice) pair, and the
    /// menu used to push a row for each: 25 rows at five creatures, 171 for
    /// Skirsdag Cultist at eight a side, 6400 at forty — three pages of one
    /// ability, with "Play land" beneath them.
    ///
    /// One ability is one row whatever the board is. The slots are asked for
    /// afterwards, one screen each, which is `n + n` rows rather than `n x n`.
    #[test]
    fn one_ability_is_one_menu_row_however_wide_the_board() {
        let v = view(Step::PrecombatMain, 8, true);
        for n in [2_u64, 5, 8, 12, 40] {
            let legal = hauberk_legal(n);
            let (display, labels) = CliPlayer::build_action_menu(&v, &legal);
            assert_eq!(display.len(), 3,
                "pass, the equip ability, concede — and nothing else at {n} creatures, \
                 got {:#?}", labels.iter().map(MenuLabel::full).collect::<Vec<_>>());
            assert!(display.iter().any(|e| matches!(e, DisplayEntry::Ability(_))),
                "the ability row asks its slots rather than naming a pair");
            let equip = labels.iter().map(MenuLabel::full)
                .find(|l| l.contains("Equip"))
                .expect("the equip ability is on the menu");
            assert!(!equip.contains("targeting"),
                "a target that is still a choice is not named on the row: {equip}");
            assert!(!equip.contains("sacrificing"),
                "nor is a sacrifice that is still a choice: {equip}");
        }
    }

    /// CR 601.2c and 601.2h: one legal option is no choice at all, so the row
    /// takes it — and therefore has to SAY so, or a single keypress commits a
    /// target and a sacrifice the player was never shown (the rule #254
    /// settled for casts).
    #[test]
    fn an_ability_with_nothing_left_to_choose_names_what_it_will_do() {
        let v = view(Step::PrecombatMain, 8, true);
        let legal = hauberk_legal(1);
        let (_, labels) = CliPlayer::build_action_menu(&v, &legal);
        let equip = labels.iter().map(MenuLabel::full)
            .find(|l| l.contains("Equip")).expect("the equip ability is on the menu");
        assert!(equip.contains("targeting"), "the forced target is named: {equip}");
        assert!(equip.contains("sacrificing"), "and the forced sacrifice: {equip}");
    }

    /// Issue #619: two Avacynian Priests aimed at the one Darkthicket Wolf
    /// read alike, and the id that tells them apart is the PRIEST's. It used
    /// to be appended after the target clause, where "#47" read as the
    /// Wolf's id. It sits by the name it identifies now — and an id that
    /// does belong to a target still sits by the target.
    #[test]
    fn a_disambiguating_id_sits_next_to_the_name_it_identifies() {
        let mut v = view(Step::PrecombatMain, 9, true);
        v.battlefield = vec![creature(47, "Avacynian Priest", 0), creature(48, "Avacynian Priest", 0),
            creature(119, "Darkthicket Wolf", 1)];
        let priest = |id: u64| mtg_engine::actions::ActivatableAbility {
            object_id: ObjectId(id),
            ability_index: 0,
            source_card_id: None,
            name: "Avacynian Priest".to_string(),
            description: "{1}, {T}: Tap target non-Human creature".to_string(),
            target_options: vec![Target::Object(ObjectId(119))],
            tap_plan: vec![],
            sorcery_speed: false,
            option_combos: vec![mtg_engine::actions::ActivatableAbilityOption {
                targets: vec![Target::Object(ObjectId(119))],
                sacrifice: None,
            }],
        };
        let rows = [CliPlayer::ability_row_label(&v, &priest(47)),
            CliPlayer::ability_row_label(&v, &priest(48))];
        let texts = CliPlayer::menu_row_texts(&rows);
        assert_ne!(texts[0], texts[1], "{texts:#?}");
        for (text, id) in texts.iter().zip([47, 48]) {
            assert!(text.starts_with(&format!("Avacynian Priest 2/2 (your) (#{id}): ")),
                "the source's id follows the source's name: {text:?}");
            assert!(text.ends_with("targeting Darkthicket Wolf 2/2 (opp)"),
                "and nothing is hung on the target's name: {text:?}");
        }

        // One source, two same-named targets: the id is the target's, and
        // goes after it.
        let mut v = v;
        v.battlefield.push(creature(120, "Darkthicket Wolf", 1));
        let at = |t: u64| {
            let mut p = priest(47);
            p.target_options = vec![Target::Object(ObjectId(t))];
            p.option_combos[0].targets = vec![Target::Object(ObjectId(t))];
            CliPlayer::ability_row_label(&v, &p)
        };
        let texts = CliPlayer::menu_row_texts(&[at(119), at(120)]);
        assert!(texts[0].ends_with("Darkthicket Wolf 2/2 (opp) (#119)"), "{texts:#?}");
        assert!(texts[1].ends_with("Darkthicket Wolf 2/2 (opp) (#120)"), "{texts:#?}");
        assert!(texts[0].starts_with("Avacynian Priest 2/2 (your): "), "{texts:#?}");
    }

    /// Issue #61: two abilities on one permanent are two decisions, and the
    /// collapse is by ability — never by permanent, and never by kind of
    /// action.
    #[test]
    fn two_abilities_on_one_permanent_stay_two_rows() {
        let v = view(Step::PrecombatMain, 8, true);
        let mut legal = hauberk_legal(3);
        let second = mtg_engine::actions::ActivatableAbility {
            object_id: ObjectId(100),
            ability_index: 1,
            source_card_id: None,
            name: "Demonmail Hauberk".to_string(),
            description: "Equip {4}".to_string(),
            target_options: vec![Target::Object(ObjectId(0))],
            tap_plan: vec![],
            sorcery_speed: false,
            option_combos: vec![mtg_engine::actions::ActivatableAbilityOption {
                targets: vec![Target::Object(ObjectId(0))],
                sacrifice: None,
            }],
        };
        legal.actions.push(Action::ActivateAbility {
            object_id: ObjectId(100),
            ability_index: 1,
            targets: vec![Target::Object(ObjectId(0))],
            tap_plan: vec![],
            sacrifice: None,
            x_value: None,
            source_card_id: None,
        });
        legal.activatable_abilities.push(second);

        let (display, labels) = CliPlayer::build_action_menu(&v, &legal);
        let rows: Vec<String> = labels.iter().map(MenuLabel::full).collect();
        assert_eq!(display.len(), 4, "pass, two abilities, concede: {rows:#?}");
        assert!(rows.iter().any(|l| l.contains("Equip—Sacrifice a creature")), "{rows:#?}");
        assert!(rows.iter().any(|l| l.contains("Equip {4}")), "{rows:#?}");
    }

    /// An enumerated activation the engine published no collapsed entry for
    /// still reaches the menu: a row that is not there is an ability the
    /// player cannot use at all.
    #[test]
    fn an_ability_with_no_collapsed_entry_still_gets_a_row() {
        let v = view(Step::PrecombatMain, 8, true);
        let mut legal = hauberk_legal(2);
        legal.activatable_abilities.clear();
        let (display, labels) = CliPlayer::build_action_menu(&v, &legal);
        assert!(display.iter().any(|e| matches!(e, DisplayEntry::Direct(_))),
            "the enumerated action is offered directly: {:#?}",
            labels.iter().map(MenuLabel::full).collect::<Vec<_>>());
        assert!(labels.iter().any(|l| l.full().contains("Activate ability")),
            "{:#?}", labels.iter().map(MenuLabel::full).collect::<Vec<_>>());
    }

    /// A chooser's way out names what it abandons: an ability's target and
    /// sacrifice screens are not a cast, and used to offer "Cancel the cast"
    /// on both. The hint line recognises either wording — it is how the one
    /// key that backs out is advertised at all (#288).
    #[test]
    fn a_chooser_names_what_its_cancel_row_abandons() {
        let v = view(Step::PrecombatMain, 1, true);
        let options = vec![Target::Object(ObjectId(1))];
        for cancel in [CANCEL_CAST, CANCEL_ACTIVATION] {
            let labels = CliPlayer::chooser_labels(&v, &options, ChooserRows::CancelOnly, cancel);
            assert_eq!(labels.last().unwrap().full(), cancel);
            assert!(CliPlayer::menu_hints(&labels, true).contains("[enter=cancel]"),
                "a chooser ending {cancel:?} is still a chooser");
        }
    }
}

#[cfg(test)]
mod land_color_tests {
    use super::CliPlayer;

    fn colored(label: &str) -> Vec<(String, char)> {
        CliPlayer::land_segments(label).into_iter()
            .filter_map(|(t, c)| c.map(|c| (t, c)))
            .collect()
    }

    /// Every basic land in a row is painted, not the first in
    /// Plains-Island-Swamp-Mountain-Forest order: "tap Forest, Plains" lost
    /// its Forest.
    #[test]
    fn every_basic_land_in_a_label_is_colored() {
        assert_eq!(colored("Cast Mayor of Avabruck (tap Forest, Plains)"),
            vec![("Forest".into(), 'G'), ("Plains".into(), 'W')]);
        assert_eq!(colored("Cast Skaab Ruinator (tap Island, Swamp, Island)"),
            vec![("Island".into(), 'U'), ("Swamp".into(), 'B'), ("Island".into(), 'U')]);
        assert_eq!(colored("Bottom Forest, Island, Swamp"),
            vec![("Forest".into(), 'G'), ("Island".into(), 'U'), ("Swamp".into(), 'B')]);
    }

    /// The runs between the names are kept whole and in order, so the
    /// printed row reads exactly as the label.
    #[test]
    fn the_segments_reassemble_the_label() {
        for label in ["Cast Mayor of Avabruck (tap Forest, Plains)", "Pass priority",
                      "Tap Mountain for mana", "Forest", "Play Plains"] {
            let joined: String = CliPlayer::land_segments(label).into_iter().map(|(t, _)| t).collect();
            assert_eq!(joined, label);
        }
        assert_eq!(CliPlayer::land_segments("Pass priority"),
            vec![("Pass priority".to_string(), None)]);
    }

    /// A land name inside another word is not a land.
    #[test]
    fn a_land_name_counts_only_as_a_whole_word() {
        assert!(colored("Cast Forestborn Wanderer").is_empty());
        assert!(colored("Cast Islandfall").is_empty());
        assert_eq!(colored("Cast Mountain's Wrath (tap Mountain)"),
            vec![("Mountain".into(), 'R'), ("Mountain".into(), 'R')]);
    }
}
