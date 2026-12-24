//! The LLM seat's "Pass until something happens": one row on every
//! priority offer, right after Pass, that passes now and keeps passing
//! every later plain priority offer without a model call until something
//! the seat would want to see happens. These tests drive the seat through
//! a fake `claude -p` (the stub backend `tests/claude_code_backend.rs`
//! uses) so that a model call is a subprocess that can be counted, and
//! hand it views built by hand so each stop condition is reached on its
//! own: a new stack entry, the seat's own turn, attackers against it, a
//! block against its attacker, its main phases, a land drop, a
//! sorcery-speed cast, a combat prompt, a prompt of another kind. The
//! recap after a stretch of unasked passes carries every event of the
//! stretch, and the row is one row.
#![cfg(unix)]

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use mtg_engine::actions::{Action, ActivatableAbility, ActivatableAbilityOption, CastTargetSpec, CastableSpell, CombatPrompt, SetPrompt, SetPromptKind};
use mtg_engine::engine::LegalActions;
use mtg_engine::ids::{CardId, ObjectId, PlayerId};
use mtg_engine::types::{CardType, ManaPool, Step};
use mtg_engine::view::{AttackTarget, CardView, GameView, OpponentView, PermanentView, StackItemView};
use mtg_player::llm::{LlmPlayer, PASS_UNTIL_ROW};
use mtg_player::Player;

const YOU: PlayerId = PlayerId(0);
const OPP: PlayerId = PlayerId(1);

/// A fake `claude` that answers every call with the action index in
/// `$DIR/answer` and records each call's stdin, so the test can count the
/// model calls and read the prompts the seat sent.
struct Fake {
    dir: PathBuf,
}

impl Fake {
    fn new(name: &str) -> Fake {
        let dir = std::env::temp_dir().join(format!("mtg-pass-until-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = format!(
            "#!/bin/sh\n\
             if [ \"$1\" = \"--version\" ]; then echo 9.9.9; exit 0; fi\n\
             CALL=$(( $(cat \"{count}\" 2>/dev/null || echo 0) + 1 )); echo $CALL > \"{count}\"\n\
             {{ echo \"=== call $CALL\"; cat; echo; echo \"ANSWER SCHEMA $MTG_LLM_ANSWER_SCHEMA\"; echo '--- end'; }} >> \"{log}\"\n\
             A=$(cat \"{answer}\" 2>/dev/null || echo 0)\n\
             T=$(cat \"{then}\" 2>/dev/null || echo '[]')\n\
             G=$(cat \"{ask_again}\" 2>/dev/null || echo false)\n\
             K=$(cat \"{attack}\" 2>/dev/null || echo '[]')\n\
             printf '{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"session_id\":\"s\",\
             \"result\":\"{{}}\",\"structured_output\":{{\"action\":%s,\"thoughts\":\"t\",\
             \"attacker_indices\":[],\"blocks\":[],\"confirm\":false,\"card_indices\":[0],\"amount\":1,\"then\":%s,\"ask_again\":%s,\"attack\":%s}},\
             \"usage\":{{\"input_tokens\":1,\"output_tokens\":1,\"cache_read_input_tokens\":0,\
             \"cache_creation_input_tokens\":0}}}}\\n' \"$A\" \"$T\" \"$G\" \"$K\"\n",
            count = dir.join("count").display(),
            log = dir.join("log.txt").display(),
            answer = dir.join("answer").display(),
            then = dir.join("then").display(),
            ask_again = dir.join("ask_again").display(),
            attack = dir.join("attack").display(),
        );
        let bin = dir.join("claude");
        std::fs::write(&bin, script).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let fake = Fake { dir };
        fake.answer(0);
        fake
    }

    /// The index the next calls answer with.
    fn answer(&self, index: usize) {
        std::fs::write(self.dir.join("answer"), index.to_string()).unwrap();
    }

    /// The plan (`then`) the next calls answer with.
    fn then(&self, names: &[&str]) {
        std::fs::write(self.dir.join("then"), serde_json::to_string(names).unwrap()).unwrap();
    }

    /// The `attack` (creatures' `#` numbers) the next calls answer with.
    fn attack(&self, ids: &[u64]) {
        std::fs::write(self.dir.join("attack"), serde_json::to_string(ids).unwrap()).unwrap();
    }

    /// The `ask_again` the next calls answer with (false until set).
    fn ask_again(&self, again: bool) {
        std::fs::write(self.dir.join("ask_again"), again.to_string()).unwrap();
    }

    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.join("log.txt")).unwrap_or_default()
            .split("=== call ").skip(1).map(str::to_string).collect()
    }

    fn seat(&self) -> LlmPlayer {
        LlmPlayer::new_claude_code_with_binary("t", &self.dir.join("claude").display().to_string())
            .with_history(0)
            .with_pass_until(true)
    }
}

/// Whether the question a call asked reads `field` of the answer: the full
/// schema the seat set beside the call has it, and not marked unread. The
/// schema sent is the same for every index question
/// (`cache_stable_schema`), so it cannot say.
fn reads(call: &str, field: &str) -> bool {
    let full = call.lines().find_map(|l| l.strip_prefix("ANSWER SCHEMA ")).expect("the full schema is set");
    let schema: serde_json::Value = serde_json::from_str(full).unwrap();
    schema["properties"].get(field).is_some_and(|f| f.get("x-unread").is_none())
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn card(id: u64, name: &str, types: Vec<CardType>, oracle: &str) -> CardView {
    CardView {
        object_id: ObjectId(id),
        card_id: CardId(0),
        name: name.to_string(),
        cost: None,
        supertypes: vec![],
        card_types: types,
        power: None,
        toughness: None,
        oracle_text: oracle.to_string(),
        owner: YOU,
        flashback_costs: vec![],
    }
}

fn perm(id: u64, name: &str, controller: PlayerId) -> PermanentView {
    PermanentView {
        object_id: ObjectId(id),
        card_id: CardId(0),
        name: name.into(),
        supertypes: vec![],
        card_types: vec![CardType::Creature],
        controller,
        owner: controller,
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

fn stack_item(id: u64, name: &str, controller: PlayerId) -> StackItemView {
    StackItemView {
        object_id: ObjectId(id),
        card_id: CardId(0),
        name: name.to_string(),
        source_id: Some(ObjectId(id)),
        controller,
        targets: vec![],
        x_value: None,
        cost: None,
        supertypes: vec![],
        card_types: vec![CardType::Creature],
        power: Some(2),
        toughness: Some(2),
        oracle_text: String::new(),
        resolving: false,
    }
}

/// A position: the seat holding a Lightning Bolt, the given turn and
/// step, the given player active.
fn view(turn: u32, step: Step, active: PlayerId) -> GameView {
    GameView {
        stack_puts: 0,
        opponent_stack_puts: 0,
        you: YOU,
        your_hand: vec![card(10, "Lightning Bolt", vec![CardType::Instant],
            "Lightning Bolt deals 3 damage to any target.")],
        your_life: 20,
        your_mana_pool: ManaPool::default(),
        your_library_size: 30,
        your_library_cards: vec![],
        your_mulligan_count: 0,
        opponents: vec![OpponentView {
            id: OPP, life: 20, hand_size: 7, library_size: 30,
            mana_pool: ManaPool::default(), mulligan_count: 0,
        }],
        battlefield: vec![],
        graveyards: vec![(YOU, vec![]), (OPP, vec![])],
        stack: vec![],
        first_strike_damage_step: false,
        creature_died_this_turn: false,
        spells_cast_this_turn: vec![],
        turn_effects: vec![],
        double_faces: Default::default(),
        nameable_cards: Default::default(),
        exile: vec![],
        step,
        active_player: active,
        priority_player: Some(YOU),
        turn_number: turn,
        display_log: vec![],
        full_log: vec![],
        revealed_names: HashMap::new(),
    }
}

fn castable(id: u64, name: &str) -> CastableSpell {
    CastableSpell {
        object_id: ObjectId(id),
        name: name.to_string(),
        is_flashback: false,
        from_graveyard: false,
        target_spec: CastTargetSpec::NoTargets,
        tap_plan: vec![],
        exile_x_from_gy_max: None,
        sacrifice_options: vec![],
        additional_cost_label: None,
        alternative_cost: None,
    }
}

fn cast(id: u64) -> Action {
    Action::CastSpell {
        object_id: ObjectId(id), targets: vec![], sacrifice: None,
        exile_count: None, exile_ids: vec![], alternative_cost: None, tap_plan: vec![],
    }
}

/// A plain priority offer: Pass, cast the Bolt, Concede.
fn offer(context: &str) -> LegalActions {
    LegalActions {
        actions: vec![Action::PassPriority, cast(10), Action::Concede],
        combat_prompt: None,
        castable_spells: vec![castable(10, "Lightning Bolt")],
        activatable_abilities: vec![],
        context: Some(context.to_string()),
        resolution_prompt: None,
        set_prompt: None,
        mana_ability_copies: vec![],
        not_again: vec![],
    }
}

/// Engage the pass-until on the opponent's turn 2, main phase 1: the
/// seat is asked once (one call) and answers with the row's index.
fn engaged_on_opponents_turn(fake: &Fake) -> LlmPlayer {
    let mut seat = fake.seat();
    let before = fake.calls().len();
    fake.answer(1);
    let chosen = seat.choose_action(&view(2, Step::PrecombatMain, OPP), &offer("OPPONENT'S TURN: Main Phase 1"));
    assert!(matches!(chosen, Action::PassPriority), "the row passes now: {chosen:?}");
    assert_eq!(fake.calls().len(), before + 1, "engaging is one call");
    fake.answer(0);
    seat
}

/// Engage it on the seat's own turn 3, main phase 1.
fn engaged_on_own_turn(fake: &Fake) -> LlmPlayer {
    let mut seat = fake.seat();
    let before = fake.calls().len();
    fake.answer(1);
    let chosen = seat.choose_action(&view(3, Step::PrecombatMain, YOU), &offer("MAIN PHASE 1"));
    assert!(matches!(chosen, Action::PassPriority), "{chosen:?}");
    assert_eq!(fake.calls().len(), before + 1, "engaging is one call");
    fake.answer(0);
    seat
}

/// The stop line the first prompt after a stop opens with.
fn stop_line(fake: &Fake) -> String {
    let last = fake.calls().pop().expect("a call was made");
    last.lines().find(|l| l.starts_with("After ") && l.contains("passed for you unasked, the pass stopped: "))
        .unwrap_or_else(|| panic!("the prompt after a stop says why it stopped:\n{last}"))
        .to_string()
}

#[test]
fn the_priority_menu_has_exactly_one_pass_until_row_right_after_pass() {
    let fake = Fake::new("row");
    let mut seat = fake.seat();
    seat.choose_action(&view(2, Step::PrecombatMain, OPP), &offer("OPPONENT'S TURN: Main Phase 1"));
    let prompt = fake.calls().pop().unwrap();
    let rows: Vec<&str> = prompt.lines().skip_while(|l| *l != "Available actions:").skip(1)
        .take_while(|l| !l.is_empty() && !l.starts_with("---")).collect();
    assert_eq!(rows[0], "0: Pass", "{prompt}");
    assert_eq!(rows[1], format!("1: {PASS_UNTIL_ROW}"), "{prompt}");
    assert_eq!(rows[2], "2: Cast Lightning Bolt", "the engine's rows follow, shifted by one: {prompt}");
    assert_eq!(rows[3], "3: Concede", "{prompt}");
    assert_eq!(rows.iter().filter(|r| r.contains("Pass until something happens")).count(), 1,
        "one row, not one per phase:\n{prompt}");

    // The row is an offer of the seat's own, so it can be left out — the
    // A/B knob, and what the tests of the engine's rows read.
    let mut plain = fake.seat().with_pass_until(false);
    plain.choose_action(&view(2, Step::PrecombatMain, OPP), &offer("OPPONENT'S TURN: Main Phase 1"));
    let prompt = fake.calls().pop().unwrap();
    assert!(!prompt.contains("Pass until something happens"), "{prompt}");
    assert!(prompt.contains("0: Pass\n1: Cast Lightning Bolt\n2: Concede"), "{prompt}");
}

#[test]
fn under_pass_until_a_plain_offer_is_passed_without_a_call() {
    let fake = Fake::new("passes");
    let mut seat = engaged_on_opponents_turn(&fake);
    // The rest of the opponent's turn, nothing on the stack, no attack:
    // every offer is passed, and the fake is never run.
    for step in [Step::BeginCombat, Step::DeclareAttackers, Step::EndCombat, Step::PostcombatMain, Step::EndStep] {
        let chosen = seat.choose_action(&view(2, step, OPP), &offer("OPPONENT'S TURN"));
        assert!(matches!(chosen, Action::PassPriority), "{step:?}: {chosen:?}");
    }
    assert_eq!(fake.calls().len(), 1, "no model call while passing:\n{:?}", fake.calls());
}

#[test]
fn a_new_entry_on_the_stack_stops_it() {
    let fake = Fake::new("stack");
    let mut seat = engaged_on_opponents_turn(&fake);
    let mut v = view(2, Step::PostcombatMain, OPP);
    v.stack.push(stack_item(40, "Grizzly Bears", OPP));
    seat.choose_action(&v, &offer("RESPOND TO opp's Grizzly Bears"));
    assert_eq!(fake.calls().len(), 2, "the opponent's spell is asked");
    assert!(stop_line(&fake).contains("Grizzly Bears (the opponent's) is on the stack"), "{}", stop_line(&fake));
}

#[test]
fn an_entry_that_was_already_on_the_stack_resolving_does_not_stop_it() {
    let fake = Fake::new("stack-unchanged");
    let mut seat = fake.seat();
    // Asked with two of the opponent's spells on the stack, the seat says
    // "go": the top one resolving and the bottom one still there is what
    // it declined to respond to, not news.
    // The view lists the stack top first (`view.rs`): the Lions on top.
    let mut v = view(2, Step::PrecombatMain, OPP);
    v.stack.push(stack_item(41, "Savannah Lions", OPP));
    v.stack.push(stack_item(40, "Grizzly Bears", OPP));
    fake.answer(1);
    seat.choose_action(&v, &offer("RESPOND TO opp's Savannah Lions"));
    fake.answer(0);
    // The top resolves: it comes off the front (#870; the stack was built
    // bottom first here, and a resolution read as a new stack).
    v.stack.remove(0);
    let chosen = seat.choose_action(&v, &offer("RESPOND TO opp's Grizzly Bears"));
    assert!(matches!(chosen, Action::PassPriority));
    assert_eq!(fake.calls().len(), 1, "the same stack, shorter, is passed unasked");
    // A different entry in the bottom one's place is new.
    v.stack.pop();
    v.stack.push(stack_item(42, "Grizzly Bears", OPP));
    seat.choose_action(&v, &offer("RESPOND TO opp's Grizzly Bears"));
    assert_eq!(fake.calls().len(), 2, "a second Bears, same name, is a new entry");
    // And at a later step anything on the stack is new, whatever it is
    // called: the stack was empty for the step to move on.
    let mut seat = engaged_on_opponents_turn(&fake);
    let mut later = view(2, Step::EndStep, OPP);
    later.stack.push(stack_item(40, "Grizzly Bears", OPP));
    seat.choose_action(&later, &offer("RESPOND TO opp's Grizzly Bears"));
    assert_eq!(fake.calls().len(), 4);
}

#[test]
fn a_second_activation_just_like_one_already_there_stops_it() {
    // The seat said "go" to the opponent's Olivia Voldaren ping. The ping
    // resolved and a second one, from the same Olivia, went on before the
    // seat had priority again: the same source id, card and name in the
    // same place. The engine's count of entries put on the stack is what
    // says it is new (#750).
    let fake = Fake::new("second-ping");
    let mut seat = fake.seat();
    let mut v = view(14, Step::Upkeep, OPP);
    v.stack.push(stack_item(120, "Olivia Voldaren ability", OPP));
    v.stack_puts = 30;
    fake.answer(1);
    seat.choose_action(&v, &offer("RESPOND TO opp's Olivia Voldaren"));
    fake.answer(0);
    // The same ping, the opponent having passed back to the seat: passed.
    assert!(matches!(seat.choose_action(&v, &offer("RESPOND TO opp's Olivia Voldaren")), Action::PassPriority));
    assert_eq!(fake.calls().len(), 1, "the entry it said go to is passed unasked");
    v.stack_puts = 31;
    seat.choose_action(&v, &offer("RESPOND TO opp's Olivia Voldaren"));
    assert_eq!(fake.calls().len(), 2, "a second ping is asked");
    assert!(stop_line(&fake).contains("Olivia Voldaren ability (the opponent's) is on the stack"), "{}", stop_line(&fake));
}

/// The upkeep and draw step hold nothing the first main phase does not,
/// and stopping at the turn's start was a call every turn that came back
/// "pass" (reports/llm-cost.md, phase 3): the turn is passed into, and its
/// first main phase is asked.
#[test]
fn the_seats_own_turn_is_passed_into_and_its_first_main_phase_asked() {
    let fake = Fake::new("own-turn");
    let mut seat = engaged_on_opponents_turn(&fake);
    for step in [Step::Upkeep, Step::Draw] {
        assert!(matches!(seat.choose_action(&view(3, step, YOU), &offer("UPKEEP")), Action::PassPriority));
    }
    assert_eq!(fake.calls().len(), 1, "the upkeep and draw are passed unasked");
    seat.choose_action(&view(3, Step::PrecombatMain, YOU), &offer("MAIN PHASE 1"));
    assert_eq!(fake.calls().len(), 2);
    assert!(stop_line(&fake).contains("your Main Phase 1"), "{}", stop_line(&fake));
}

/// A first main phase with nothing on offer is passed by the engine and
/// never reaches the seat; the pass ran on past it into the opponent's next
/// turn, passing an instant's window there unasked (#972). The first offer
/// after it stops it, on that turn or the opponent's next.
#[test]
fn a_first_main_phase_that_went_by_unasked_still_stops_it() {
    let fake = Fake::new("main-went-by");
    // Turn 3's main phase never came; the next offer is its end step.
    let mut seat = engaged_on_opponents_turn(&fake);
    seat.choose_action(&view(3, Step::EndStep, YOU), &offer("END STEP"));
    assert_eq!(fake.calls().len(), 2, "the end step after an unseen first main phase is asked");
    assert!(stop_line(&fake).contains("your first main phase went by"), "{}", stop_line(&fake));
    // Nor did turn 3 offer anything: the opponent's turn 4 is asked.
    let mut seat = engaged_on_opponents_turn(&fake);
    seat.choose_action(&view(4, Step::EndStep, OPP), &offer("OPPONENT'S TURN: End Step"));
    assert_eq!(fake.calls().len(), 4, "the opponent's next turn is asked");
    assert!(stop_line(&fake).contains("your first main phase went by"), "{}", stop_line(&fake));
    // Engaged in the seat's own main phase, the opponent's next turn is on
    // the way to the next one, and is passed.
    let mut seat = engaged_on_own_turn(&fake);
    assert!(matches!(seat.choose_action(&view(4, Step::EndStep, OPP), &offer("OPPONENT'S TURN: End Step")), Action::PassPriority));
    assert_eq!(fake.calls().len(), 5, "the opponent's turn before the seat's next is passed");
    // Asked to attack on turn 3, the seat has that turn in hand: the offer
    // after its declaration is passed, not stopped as "went by".
    let mut seat = engaged_on_opponents_turn(&fake);
    let mut v = view(3, Step::DeclareAttackers, YOU);
    v.battlefield.push(perm(30, "Savannah Lions", YOU));
    v.battlefield.push(perm(31, "Grizzly Bears", YOU));
    seat.choose_combat(&v, &CombatPrompt::ChooseAttackers {
        eligible: vec![ObjectId(30), ObjectId(31)], must_attack: vec![],
        defending_player: OPP, defending_planeswalkers: vec![],
    });
    assert_eq!(fake.calls().len(), 7, "the attack is asked");
    assert!(matches!(seat.choose_action(&view(3, Step::DeclareAttackers, YOU), &offer("AFTER ATTACKERS DECLARED")), Action::PassPriority));
    assert_eq!(fake.calls().len(), 7, "the offer after the declaration is passed");
}

/// An attack on the seat is asked once, after blocks: the window a trick
/// or a removal spell is cast in. Before blocks it was asked too, and that
/// was a second call per attack whose answer a person gives after blocks
/// just as well (reports/llm-cost.md, phase 3).
#[test]
fn an_attack_on_the_seat_stops_it_once_blocks_are_in() {
    let fake = Fake::new("attacked");
    let mut seat = engaged_on_opponents_turn(&fake);
    let mut bears = perm(40, "Grizzly Bears", OPP);
    bears.attacking = Some(AttackTarget::Player(YOU));
    let mut v = view(2, Step::DeclareAttackers, OPP);
    v.battlefield.push(bears.clone());
    assert!(matches!(seat.choose_action(&v, &offer("AFTER ATTACKERS DECLARED")), Action::PassPriority));
    assert_eq!(fake.calls().len(), 1, "before blocks the attack is passed");
    let mut v = view(2, Step::DeclareBlockers, OPP);
    v.battlefield.push(bears);
    seat.choose_action(&v, &offer("AFTER BLOCKERS DECLARED"));
    assert_eq!(fake.calls().len(), 2, "after blocks it is asked");
    let line = stop_line(&fake);
    assert!(line.contains("the opponent is attacking you with Grizzly Bears") && line.contains("blocks are in"), "{line}");

    // The opponent's combat with nobody attacking is not an attack.
    let mut seat = engaged_on_opponents_turn(&fake);
    let mut v = view(2, Step::DeclareBlockers, OPP);
    v.battlefield.push(perm(40, "Grizzly Bears", OPP));
    let chosen = seat.choose_action(&v, &offer("OPPONENT'S TURN: Declare Blockers"));
    assert!(matches!(chosen, Action::PassPriority));
    assert_eq!(fake.calls().len(), 3);
}

#[test]
fn a_block_against_the_seats_attacker_stops_it() {
    let fake = Fake::new("blocked");
    let mut seat = engaged_on_own_turn(&fake);
    let mut v = view(3, Step::DeclareBlockers, YOU);
    let mut lions = perm(30, "Savannah Lions", YOU);
    lions.attacking = Some(AttackTarget::Player(OPP));
    lions.blocked = true;
    lions.blocked_by = vec![ObjectId(40)];
    v.battlefield.push(lions);
    let mut bears = perm(40, "Grizzly Bears", OPP);
    bears.blocking = vec![ObjectId(30)];
    v.battlefield.push(bears);
    seat.choose_action(&v, &offer("AFTER BLOCKERS DECLARED"));
    assert_eq!(fake.calls().len(), 2, "a block is the moment for a trick");
    assert!(stop_line(&fake).contains("your attacker is blocked: Savannah Lions"), "{}", stop_line(&fake));

    // An unblocked attack is passed through to damage.
    let mut seat = engaged_on_own_turn(&fake);
    let mut v = view(3, Step::DeclareBlockers, YOU);
    let mut lions = perm(30, "Savannah Lions", YOU);
    lions.attacking = Some(AttackTarget::Player(OPP));
    v.battlefield.push(lions);
    let chosen = seat.choose_action(&v, &offer("AFTER BLOCKERS DECLARED"));
    assert!(matches!(chosen, Action::PassPriority));
    assert_eq!(fake.calls().len(), 3);
}

#[test]
fn the_seats_next_main_phase_stops_it() {
    let fake = Fake::new("main");
    // Engaged in main phase 1: combat is passed, main phase 2 is asked.
    let mut seat = engaged_on_own_turn(&fake);
    for step in [Step::BeginCombat, Step::DeclareAttackers, Step::EndCombat] {
        assert!(matches!(seat.choose_action(&view(3, step, YOU), &offer("BEGIN COMBAT")), Action::PassPriority));
    }
    assert_eq!(fake.calls().len(), 1);
    // Main phase 2 with only an instant on offer holds nothing an instant
    // window does not: passed.
    assert!(matches!(seat.choose_action(&view(3, Step::PostcombatMain, YOU), &offer("MAIN PHASE 2")), Action::PassPriority));
    assert_eq!(fake.calls().len(), 1, "a second main phase with nothing at sorcery speed is passed");
    // With a land to play, it is asked.
    let mut with_land = offer("MAIN PHASE 2");
    with_land.actions.insert(1, Action::PlayLand { object_id: ObjectId(11) });
    seat.choose_action(&view(3, Step::PostcombatMain, YOU), &with_land);
    assert_eq!(fake.calls().len(), 2);
    assert!(stop_line(&fake).contains("you can play a land"), "{}", stop_line(&fake));

    // Engaged on the opponent's turn: the seat's main phase 1 is asked
    // even when the offers before it were the engine's to pass.
    let mut seat = engaged_on_opponents_turn(&fake);
    seat.choose_action(&view(3, Step::PrecombatMain, YOU), &offer("MAIN PHASE 1"));
    assert_eq!(fake.calls().len(), 4);
    assert!(stop_line(&fake).contains("your Main Phase 1"), "{}", stop_line(&fake));
}

#[test]
fn a_land_drop_or_a_sorcery_speed_cast_in_the_same_main_phase_stops_it() {
    let fake = Fake::new("sorcery");
    // The seat cast something at main phase 1 and said "go" to let it
    // resolve; back at the same main phase with an instant only, there is
    // nothing new to ask.
    let mut seat = engaged_on_own_turn(&fake);
    let chosen = seat.choose_action(&view(3, Step::PrecombatMain, YOU), &offer("MAIN PHASE 1"));
    assert!(matches!(chosen, Action::PassPriority));
    assert_eq!(fake.calls().len(), 1, "the same main phase with only an instant on offer is passed");

    // With a land to play, it is asked.
    let mut seat = engaged_on_own_turn(&fake);
    let mut with_land = offer("MAIN PHASE 1");
    with_land.actions.insert(1, Action::PlayLand { object_id: ObjectId(11) });
    seat.choose_action(&view(3, Step::PrecombatMain, YOU), &with_land);
    assert_eq!(fake.calls().len(), 3);
    assert!(stop_line(&fake).contains("you can play a land"), "{}", stop_line(&fake));

    // With a creature castable, it is asked; the Bolt alone was not.
    let mut seat = engaged_on_own_turn(&fake);
    let mut v = view(3, Step::PrecombatMain, YOU);
    v.your_hand.push(card(12, "Grizzly Bears", vec![CardType::Creature], ""));
    let mut with_bears = offer("MAIN PHASE 1");
    with_bears.actions.insert(2, cast(12));
    with_bears.castable_spells.push(castable(12, "Grizzly Bears"));
    seat.choose_action(&v, &with_bears);
    assert_eq!(fake.calls().len(), 5);
    assert!(stop_line(&fake).contains("you could cast Grizzly Bears at sorcery speed"), "{}", stop_line(&fake));

    // A flash creature is instant-speed, like the Bolt.
    let mut seat = engaged_on_own_turn(&fake);
    let mut v = view(3, Step::PrecombatMain, YOU);
    v.your_hand.push(card(13, "Ambush Viper", vec![CardType::Creature], "Flash\nDeathtouch"));
    let mut with_viper = offer("MAIN PHASE 1");
    with_viper.actions.insert(2, cast(13));
    with_viper.castable_spells.push(castable(13, "Ambush Viper"));
    assert!(matches!(seat.choose_action(&v, &with_viper), Action::PassPriority));
    assert_eq!(fake.calls().len(), 6);
}

#[test]
fn a_sorcery_speed_activation_in_the_same_main_phase_stops_it_whatever_its_text() {
    // Brain Weevil's sacrifice is activate-only-as-a-sorcery, and its text
    // ("Sacrifice: Target player discards two cards") does not say so: the
    // seat used to read sorcery speed from the words and passed it (#751).
    let fake = Fake::new("weevil");
    let ability = |id: u64, name: &str, desc: &str, sorcery_speed: bool| ActivatableAbility {
        object_id: ObjectId(id), ability_index: 0, source_card_id: None,
        name: name.to_string(), description: desc.to_string(),
        target_options: vec![], tap_plan: vec![],
        option_combos: vec![ActivatableAbilityOption { targets: vec![], sacrifice: None }],
        sorcery_speed,
    };
    let activate = |id: u64| Action::ActivateAbility {
        object_id: ObjectId(id), ability_index: 0, targets: vec![], tap_plan: vec![],
        sacrifice: None, x_value: None, source_card_id: None,
    };
    // An instant-speed ability is passed, like the Bolt.
    let mut seat = engaged_on_own_turn(&fake);
    let mut with_pump = offer("MAIN PHASE 1");
    with_pump.actions.insert(2, activate(22));
    with_pump.activatable_abilities.push(ability(22, "Darkthicket Wolf", "{2}{G}: +2/+2 until end of turn", false));
    assert!(matches!(seat.choose_action(&view(3, Step::PrecombatMain, YOU), &with_pump), Action::PassPriority));
    assert_eq!(fake.calls().len(), 1);
    // A sorcery-speed one is asked.
    let mut seat = engaged_on_own_turn(&fake);
    let mut with_weevil = offer("MAIN PHASE 1");
    with_weevil.actions.insert(2, activate(63));
    with_weevil.activatable_abilities.push(ability(63, "Brain Weevil", "Sacrifice: Target player discards two cards", true));
    seat.choose_action(&view(3, Step::PrecombatMain, YOU), &with_weevil);
    assert_eq!(fake.calls().len(), 3);
    assert!(stop_line(&fake).contains("you could activate Brain Weevil"), "{}", stop_line(&fake));
}

/// A combat declaration is always asked; the pass-until carries on past
/// it, and declaring attackers starts one when none was running. Ending it
/// there made the very next offer, in the step just declared in, a call
/// that came back "pass" (reports/llm-cost.md, phase 3).
#[test]
fn a_combat_prompt_is_asked_and_the_pass_carries_on_past_it() {
    let fake = Fake::new("combat");
    let mut seat = engaged_on_own_turn(&fake);
    let mut v = view(3, Step::DeclareAttackers, YOU);
    v.battlefield.push(perm(30, "Savannah Lions", YOU));
    v.battlefield.push(perm(31, "Grizzly Bears", YOU));
    let prompt = CombatPrompt::ChooseAttackers {
        eligible: vec![ObjectId(30), ObjectId(31)], must_attack: vec![],
        defending_player: OPP, defending_planeswalkers: vec![],
    };
    seat.choose_combat(&v, &prompt);
    assert_eq!(fake.calls().len(), 2, "the attack is asked");
    // The pass carries on: the next plain offer is passed.
    let chosen = seat.choose_action(&view(3, Step::DeclareAttackers, YOU), &offer("AFTER ATTACKERS DECLARED"));
    assert!(matches!(chosen, Action::PassPriority));
    assert_eq!(fake.calls().len(), 2, "the offer after the declaration is passed");

    // A seat that was not passing starts to once it has declared attackers.
    let mut fresh = fake.seat();
    fresh.choose_combat(&v, &prompt);
    assert_eq!(fake.calls().len(), 3);
    let chosen = fresh.choose_action(&view(3, Step::DeclareAttackers, YOU), &offer("AFTER ATTACKERS DECLARED"));
    assert!(matches!(chosen, Action::PassPriority));
    assert_eq!(fake.calls().len(), 3, "declaring attackers is followed by passing");

    let mut seat = engaged_on_opponents_turn(&fake);
    let mut v = view(2, Step::DeclareBlockers, OPP);
    v.battlefield.push(perm(30, "Savannah Lions", YOU));
    v.battlefield.push(perm(31, "Grizzly Bears", YOU));
    let mut attacker = perm(40, "Walking Corpse", OPP);
    attacker.attacking = Some(AttackTarget::Player(YOU));
    v.battlefield.push(attacker);
    let prompt = CombatPrompt::ChooseBlockers {
        eligible_blockers: vec![ObjectId(30), ObjectId(31)], attackers: vec![ObjectId(40)],
        legal_blocks: [(ObjectId(30), vec![ObjectId(40)]), (ObjectId(31), vec![ObjectId(40)])].into_iter().collect(),
        min_blockers: HashMap::new(),
    };
    seat.choose_combat(&v, &prompt);
    assert_eq!(fake.calls().len(), 5, "the block is asked");
    // After blocks, the trick window is asked.
    let mut after = view(2, Step::DeclareBlockers, OPP);
    after.battlefield.clone_from(&v.battlefield);
    seat.choose_action(&after, &offer("AFTER BLOCKERS DECLARED"));
    assert_eq!(fake.calls().len(), 6);
    assert!(stop_line(&fake).contains("blocks are in"), "{}", stop_line(&fake));
}

/// A prompt that is not a priority pass is always asked. It ends the
/// pass only when the opponent's spell or ability has gone on the stack
/// since the pass began (#862): the seat's own discard to hand size, its
/// own trigger, the X or the target of its own planned cast are part of
/// what it said "go" to.
#[test]
fn a_prompt_of_another_kind_is_asked_and_stops_it_only_after_the_opponent_acted() {
    let fake = Fake::new("other");
    let discard = LegalActions {
        actions: vec![],
        combat_prompt: None,
        castable_spells: vec![],
        activatable_abilities: vec![],
        context: Some("DISCARD 1 CARD".to_string()),
        resolution_prompt: None,
        set_prompt: Some(SetPrompt {
            kind: SetPromptKind::DiscardToHandSize, player: YOU,
            options: vec![ObjectId(10), ObjectId(12)], min: 1, max: 1,
        }),
        mana_ability_copies: vec![],
        not_again: vec![],
    };
    let mut v = view(3, Step::Cleanup, YOU);
    v.your_hand.push(card(12, "Grizzly Bears", vec![CardType::Creature], ""));

    // Its own discard: asked, and the pass goes on.
    let mut seat = engaged_on_own_turn(&fake);
    seat.choose_action(&v, &discard);
    assert_eq!(fake.calls().len(), 2, "the discard is asked");
    seat.choose_action(&view(4, Step::Upkeep, OPP), &offer("OPPONENT'S TURN: Upkeep"));
    assert_eq!(fake.calls().len(), 2, "and the pass goes on");

    // The same prompt after the opponent cast something: asked, and over.
    let mut seat = engaged_on_own_turn(&fake);
    v.opponent_stack_puts = 1;
    seat.choose_action(&v, &discard);
    assert_eq!(fake.calls().len(), 4, "the discard is asked");
    assert!(stop_line(&fake).contains("you are asked something else: DISCARD 1 CARD"), "{}", stop_line(&fake));
    let mut next = view(4, Step::Upkeep, OPP);
    next.opponent_stack_puts = 1;
    seat.choose_action(&next, &offer("OPPONENT'S TURN: Upkeep"));
    assert_eq!(fake.calls().len(), 5, "over: the next plain offer is asked");
}

/// #861: an instant or flash creature the opponent cast while the engine
/// passed for this seat (it had nothing to respond with) is gone from the
/// stack by the seat's next offer. There is no window left to answer it,
/// and the board shows it: the pass goes on (a planned attack and a plan
/// stop, `what_the_opponent_cast_unseen_stops_the_attack_and_the_plan`).
#[test]
fn the_opponents_spell_that_resolved_unseen_does_not_stop_it() {
    let fake = Fake::new("unseen");
    let mut seat = engaged_on_opponents_turn(&fake);
    let mut v = view(2, Step::EndStep, OPP);
    v.opponent_stack_puts = 1;
    seat.choose_action(&v, &offer("OPPONENT'S TURN: End Step"));
    assert_eq!(fake.calls().len(), 1, "passed unasked");
}

#[test]
fn the_recap_after_a_stretch_of_unasked_passes_carries_every_event() {
    let fake = Fake::new("recap");
    let mut seat = fake.seat();
    let mut v = view(2, Step::PrecombatMain, OPP);
    v.display_log = vec!["── Turn 2 (p1) ──".to_string(), "p1 played Swamp".to_string()];
    fake.answer(1);
    seat.choose_action(&v, &offer("OPPONENT'S TURN: Main Phase 1"));
    fake.answer(0);
    // Four offers passed unasked, each with more in the log.
    let events = [
        "p1 cast Walking Corpse", "p1's Walking Corpse resolved", "p1 attacks with Walking Corpse",
        "p1's Walking Corpse deals 2 damage to p0", "── Turn 3 (p0) ──", "p0 drew a card",
    ];
    for (k, step) in [Step::BeginCombat, Step::DeclareAttackers, Step::CombatDamage, Step::EndStep].iter().enumerate() {
        v.step = *step;
        v.display_log.push(events[k].to_string());
        assert!(matches!(seat.choose_action(&v, &offer("OPPONENT'S TURN")), Action::PassPriority));
    }
    assert_eq!(fake.calls().len(), 1);
    // The stop: the seat's first main phase. Its prompt carries the
    // whole stretch.
    let mut own = view(3, Step::PrecombatMain, YOU);
    own.display_log = v.display_log.clone();
    own.display_log.push(events[4].to_string());
    own.display_log.push(events[5].to_string());
    seat.choose_action(&own, &offer("MAIN PHASE 1"));
    let prompt = fake.calls().pop().unwrap();
    let recap = prompt.split("Recent events:\n").nth(1).unwrap_or_else(|| panic!("a recap:\n{prompt}"));
    // (Each in the seat's you/opp vocabulary; the wording is the
    // rewriter's, what matters here is that none is dropped.)
    for expected in ["Opp cast Walking Corpse", "Walking Corpse resolved", "Opp attacks with Walking Corpse",
                     "Walking Corpse deals 2 damage to", "── Turn 3 (your turn) ──", "You drew a card"] {
        assert!(recap.contains(expected), "the recap is missing {expected:?}:\n{prompt}");
    }
    assert!(!recap.contains("played Swamp"), "what the engaging prompt already carried is not repeated:\n{prompt}");
    assert!(prompt.contains("After 4 priority offers passed for you unasked, the pass stopped: your Main Phase 1"), "{prompt}");
    let stop = prompt.find("the pass stopped").unwrap();
    assert!(stop < prompt.find("Recent events:").unwrap(), "the stop line comes before the recap:\n{prompt}");
}

#[test]
fn a_new_game_forgets_it() {
    let fake = Fake::new("new-game");
    let mut seat = engaged_on_opponents_turn(&fake);
    let registry = mtg_engine::cards::CardRegistry::with_all_cards();
    seat.init_conversation(&[("Lightning Bolt".to_string(), 4)], "", &registry, mtg_player::llm::MatchFormat::best_of(3));
    seat.choose_action(&view(1, Step::PrecombatMain, OPP), &offer("OPPONENT'S TURN: Main Phase 1"));
    assert_eq!(fake.calls().len(), 2, "game two's first offer is asked");
    let prompt = fake.calls().pop().unwrap();
    assert!(!prompt.contains("the pass stopped"), "{prompt}");
}

#[test]
fn the_knob_turns_the_row_off() {
    use mtg_player::llm::{pass_until_enabled, PASS_UNTIL_ENV};
    std::env::remove_var(PASS_UNTIL_ENV);
    assert!(pass_until_enabled(), "offered by default");
    for off in ["off", "OFF", "0", "false", "no"] {
        std::env::set_var(PASS_UNTIL_ENV, off);
        assert!(!pass_until_enabled(), "{off:?} turns it off");
    }
    std::env::set_var(PASS_UNTIL_ENV, "on");
    assert!(pass_until_enabled());
    std::env::remove_var(PASS_UNTIL_ENV);
}

/// Nobody answers their own spell: while everything on the stack is the
/// seat's, the offer is passed without a call, pass-until or not — it was
/// about one call per spell the seat cast, and every one came back "pass"
/// (reports/llm-cost.md, phase 3). Something of the opponent's on top of
/// it is asked.
#[test]
fn the_seats_own_spell_on_the_stack_is_passed_without_a_call() {
    let fake = Fake::new("own-stack");
    let mut seat = fake.seat();
    let mut v = view(3, Step::PrecombatMain, YOU);
    v.stack.push(stack_item(50, "Kalonian Tusker", YOU));
    let chosen = seat.choose_action(&v, &offer("RESPOND TO your Kalonian Tusker"));
    assert!(matches!(chosen, Action::PassPriority), "{chosen:?}");
    assert_eq!(fake.calls().len(), 0, "the seat is not asked to respond to itself");
    v.stack.push(stack_item(51, "Lightning Bolt", OPP));
    seat.choose_action(&v, &offer("RESPOND TO opp's Lightning Bolt"));
    assert_eq!(fake.calls().len(), 1, "the opponent's response is asked");
    // With the knob off the seat is asked everything, as before.
    let mut plain = fake.seat().with_pass_until(false);
    let mut v = view(3, Step::PrecombatMain, YOU);
    v.stack.push(stack_item(50, "Kalonian Tusker", YOU));
    plain.choose_action(&v, &offer("RESPOND TO your Kalonian Tusker"));
    assert_eq!(fake.calls().len(), 2);
}

/// The seat's own main phase with a land and two creatures in hand: Pass,
/// pass-until, Play Forest, cast Grizzly Bears, cast the Bolt, Concede —
/// with the Savannah Lions not yet castable (it needs the Forest).
fn main_phase(stack: Vec<StackItemView>, lions_castable: bool, land: bool) -> (GameView, LegalActions) {
    let mut v = view(3, Step::PrecombatMain, YOU);
    v.your_hand.push(card(11, "Forest", vec![CardType::Land], ""));
    v.your_hand.push(card(12, "Grizzly Bears", vec![CardType::Creature], ""));
    v.your_hand.push(card(13, "Savannah Lions", vec![CardType::Creature], ""));
    if !land {
        v.your_hand.retain(|c| c.name != "Forest");
    }
    v.stack = stack;
    let mut legal = offer("MAIN PHASE 1");
    if land {
        legal.actions.insert(1, Action::PlayLand { object_id: ObjectId(11) });
    }
    legal.actions.insert(1, cast(12));
    legal.castable_spells.push(castable(12, "Grizzly Bears"));
    if lions_castable {
        legal.actions.insert(1, cast(13));
        legal.castable_spells.push(castable(13, "Savannah Lions"));
    }
    (v, legal)
}

/// "Forest, then the Bears, then the Lions" is one answer: the seat plays
/// its land and each planned card is taken without a call as soon as the
/// stack is empty, its own spells on the stack are passed, and the plan's
/// end passes until something happens. It was a call per card
/// (reports/llm-cost.md, phase 3).
#[test]
fn a_main_phase_plan_is_played_out_without_further_calls() {
    let fake = Fake::new("plan");
    let mut seat = fake.seat();
    let (v, legal) = main_phase(vec![], false, true);
    // Rows: 0 Pass, 1 pass-until, 2 Cast Grizzly Bears, 3 Play Forest, ...
    fake.answer(3);
    fake.then(&["Grizzly Bears", "Savannah Lions"]);
    let chosen = seat.choose_action(&v, &legal);
    assert!(matches!(chosen, Action::PlayLand { object_id: ObjectId(11) }), "{chosen:?}");
    assert_eq!(fake.calls().len(), 1);
    assert!(reads(&fake.calls()[0], "then"), "the main phase offers a plan");
    fake.then(&[]);

    // The Forest is down: the Bears are cast without a call.
    let (v, legal) = main_phase(vec![], true, false);
    let chosen = seat.choose_action(&v, &legal);
    assert!(matches!(chosen, Action::CastSpell { object_id: ObjectId(12), .. }), "{chosen:?}");
    // Its own Bears on the stack: passed.
    let (v, legal) = main_phase(vec![stack_item(12, "Grizzly Bears", YOU)], true, false);
    assert!(matches!(seat.choose_action(&v, &legal), Action::PassPriority));
    // Then the Lions.
    let (mut v, mut legal) = main_phase(vec![], true, false);
    v.your_hand.retain(|c| c.name != "Grizzly Bears");
    legal.castable_spells.retain(|c| c.name != "Grizzly Bears");
    legal.actions.retain(|a| !matches!(a, Action::CastSpell { object_id: ObjectId(12), .. }));
    let chosen = seat.choose_action(&v, &legal);
    assert!(matches!(chosen, Action::CastSpell { object_id: ObjectId(13), .. }), "{chosen:?}");
    // The plan is done, and with only the Bolt left the seat passes on.
    let mut v = view(3, Step::PrecombatMain, YOU);
    v.your_hand.retain(|_| true);
    assert!(matches!(seat.choose_action(&v, &offer("MAIN PHASE 1")), Action::PassPriority));
    assert_eq!(fake.calls().len(), 1, "the whole plan was one call:\n{:?}", fake.calls());
}

/// The plan is the seat's own until something happens that it did not
/// plan for: the opponent responding, or a card that cannot be cast when
/// its turn comes. Then it is asked, told why the plan stopped.
#[test]
fn a_plan_stops_and_asks_when_the_opponent_responds_or_a_card_cannot_be_cast() {
    let fake = Fake::new("plan-stop");
    let mut seat = fake.seat();
    let (v, legal) = main_phase(vec![], false, true);
    fake.answer(3);
    fake.then(&["Grizzly Bears", "Savannah Lions"]);
    seat.choose_action(&v, &legal);
    fake.then(&[]);
    fake.answer(0);
    let (v, legal) = main_phase(vec![], true, false);
    assert!(matches!(seat.choose_action(&v, &legal), Action::CastSpell { object_id: ObjectId(12), .. }));
    // The opponent answers the Bears with a Bolt of its own: on top, which
    // the view lists first (`view.rs`, top of stack first). The stack was
    // built bottom first here, which is how the test passed while the seat
    // was told its own Bears had stopped its plan (#870).
    let (v, legal) = main_phase(vec![stack_item(40, "Lightning Bolt", OPP), stack_item(12, "Grizzly Bears", YOU)], true, false);
    seat.choose_action(&v, &legal);
    assert_eq!(fake.calls().len(), 2, "the response is asked");
    let prompt = fake.calls().pop().unwrap();
    assert!(prompt.contains("Your plan stopped before Savannah Lions: Lightning Bolt (the opponent's) is on the stack."),
        "{prompt}");

    // A planned card that cannot be cast when its turn comes.
    let mut seat = fake.seat();
    let (v, legal) = main_phase(vec![], false, true);
    fake.answer(3);
    fake.then(&["Savannah Lions"]);
    seat.choose_action(&v, &legal);
    fake.then(&[]);
    fake.answer(0);
    let (v, legal) = main_phase(vec![], false, false);
    seat.choose_action(&v, &legal);
    assert_eq!(fake.calls().len(), 4, "asked, the Lions being uncastable");
    let prompt = fake.calls().pop().unwrap();
    assert!(prompt.contains("Your plan stopped before Savannah Lions: Savannah Lions cannot be played or cast now."), "{prompt}");
}

/// A plan rides on a play. Where none can be made — the opponent's turn,
/// a non-empty stack, the knob off — the schema does not offer one; and a
/// plan sent with Pass whose first card cannot be played asks the seat
/// again (#860).
#[test]
fn a_plan_is_offered_only_where_one_can_be_made_and_kept_only_with_a_play() {
    let fake = Fake::new("plan-where");
    let mut seat = fake.seat();
    seat.choose_action(&view(2, Step::PrecombatMain, OPP), &offer("OPPONENT'S TURN: Main Phase 1"));
    assert!(!reads(&fake.calls()[0], "then"), "not on the opponent's turn");
    let mut plain = fake.seat().with_pass_until(false);
    let (v, legal) = main_phase(vec![], false, true);
    plain.choose_action(&v, &legal);
    assert!(!reads(&fake.calls()[1], "then"), "not with the knob off");

    // Pass with a plan whose first card cannot be played: the plan stops
    // and the seat is asked, there and then, with why (#860) — as a plan
    // that stops after a play asks it. Carrying out the pass ended the
    // main phase with the Forest after the Lions never played.
    let mut seat2 = fake.seat();
    fake.answer(0);
    fake.then(&["Savannah Lions", "Forest"]);
    let (v, legal) = main_phase(vec![], false, true);
    fake.answer(0);
    let first = seat2.choose_action(&v, &legal);
    assert_eq!(fake.calls().len(), 4, "asked again in the same decision");
    let prompt = fake.calls().pop().unwrap();
    assert!(prompt.contains("Your plan stopped before Savannah Lions, Forest: Savannah Lions cannot be played or cast now."), "{prompt}");
    // The fake answered the same again: asked once, the second stop passes.
    assert!(matches!(first, Action::PassPriority), "{first:?}");
    fake.then(&[]);
}

/// #860, the land the issue lost: Pass with `then: [Lions, Forest]` where
/// the Lions cannot be cast. The re-ask answers "play the Forest", and it
/// is played.
#[test]
fn a_pass_whose_plan_stops_at_once_asks_again_and_takes_the_new_answer() {
    let fake = Fake::new("plan-pass-stop");
    let mut seat = fake.seat();
    let (v, legal) = main_phase(vec![], false, true);
    // Rows: 0 Pass, 1 pass-until, 2 Cast Grizzly Bears, 3 Play Forest, ...
    let script = fake.dir.join("claude");
    let text = std::fs::read_to_string(&script).unwrap();
    // The second call answers row 3 with no plan.
    let text = text.replace("A=$(cat", "if [ \"$CALL\" -ge 2 ]; then echo 3 > \"$(dirname \"$0\")/answer\"; echo '[]' > \"$(dirname \"$0\")/then\"; fi\nA=$(cat");
    std::fs::write(&script, text).unwrap();
    fake.answer(0);
    fake.then(&["Savannah Lions", "Forest"]);
    let chosen = seat.choose_action(&v, &legal);
    assert!(matches!(chosen, Action::PlayLand { object_id: ObjectId(11) }), "{chosen:?}");
    let calls = fake.calls();
    assert_eq!(calls.len(), 2, "one answer, one re-ask");
    assert!(calls[1].contains("Your plan stopped before Savannah Lions, Forest"), "{}", calls[1]);
}

/// `{"action": 0, "then": ["Forest"]}` — Pass, with the land planned —
/// is a model meaning "play the Forest": a pass in a main phase with an
/// empty stack ends the phase, so the plan has no "after" to wait for.
/// Read as a pass it skipped the land drop, on one replayed real position
/// in six (reports/llm-cost.md, phase 3). The plan starts now.
#[test]
fn a_pass_answered_with_a_plan_starts_the_plan_now() {
    let fake = Fake::new("plan-pass");
    let mut seat = fake.seat();
    let (v, legal) = main_phase(vec![], false, true);
    fake.answer(0);
    fake.then(&["Forest", "Grizzly Bears"]);
    let chosen = seat.choose_action(&v, &legal);
    assert!(matches!(chosen, Action::PlayLand { object_id: ObjectId(11) }), "{chosen:?}");
    fake.then(&[]);
    let (v, legal) = main_phase(vec![], true, false);
    let chosen = seat.choose_action(&v, &legal);
    assert!(matches!(chosen, Action::CastSpell { object_id: ObjectId(12), .. }), "{chosen:?}");
    assert_eq!(fake.calls().len(), 1, "the plan ran on the one answer");

    // The pass-until row with a plan is read the same way.
    let mut seat = fake.seat();
    let (v, legal) = main_phase(vec![], false, true);
    fake.answer(1);
    fake.then(&["Forest"]);
    assert!(matches!(seat.choose_action(&v, &legal), Action::PlayLand { object_id: ObjectId(11) }));
    fake.then(&[]);
}

/// A land with nothing after it is one answer, not two: `ask_again: false`
/// ends the main phase as the end of a plan does, and the seat is not
/// asked it again for the creature it chose not to cast — its next
/// question is the next thing that happens. An empty plan used to mean
/// "ask me again", which was one call in six of a game spent saying
/// "nothing else" (reports/llm-cost.md, phase 3). `ask_again: true` asks.
#[test]
fn a_play_with_nothing_after_it_ends_the_main_phase_in_one_call() {
    let fake = Fake::new("done-here");
    let mut seat = fake.seat();
    let (v, legal) = main_phase(vec![], false, true);
    // Rows: 0 Pass, 1 pass-until, 2 Cast Grizzly Bears, 3 Play Forest, ...
    fake.answer(3);
    fake.then(&[]);
    fake.ask_again(false);
    assert!(matches!(seat.choose_action(&v, &legal), Action::PlayLand { object_id: ObjectId(11) }));
    assert!(reads(&fake.calls()[0], "then"));
    // The Forest is down and the Lions castable: passed, unasked.
    let (v, legal) = main_phase(vec![], true, false);
    assert!(matches!(seat.choose_action(&v, &legal), Action::PassPriority));
    assert_eq!(fake.calls().len(), 1, "the main phase was one call");
    // The next main phase of its own is asked.
    let (mut v, legal) = main_phase(vec![], true, false);
    v.turn_number = 5;
    seat.choose_action(&v, &legal);
    assert_eq!(fake.calls().len(), 2);

    // Asked again, where the seat asked to be.
    let mut seat = fake.seat();
    let (v, legal) = main_phase(vec![], false, true);
    fake.ask_again(true);
    seat.choose_action(&v, &legal);
    let (v, legal) = main_phase(vec![], true, false);
    seat.choose_action(&v, &legal);
    assert_eq!(fake.calls().len(), 4, "asked again in the same main phase");

    // And at the end of a plan.
    let mut seat = fake.seat();
    let (v, legal) = main_phase(vec![], false, true);
    fake.then(&["Grizzly Bears"]);
    seat.choose_action(&v, &legal);
    fake.then(&[]);
    let (v, legal) = main_phase(vec![], true, false);
    assert!(matches!(seat.choose_action(&v, &legal), Action::CastSpell { object_id: ObjectId(12), .. }));
    assert_eq!(fake.calls().len(), 5, "the plan's card was not a call");
    let (mut v, mut legal) = main_phase(vec![], true, false);
    v.your_hand.retain(|c| c.name != "Grizzly Bears");
    legal.castable_spells.retain(|c| c.name != "Grizzly Bears");
    seat.choose_action(&v, &legal);
    assert_eq!(fake.calls().len(), 6, "asked again once the plan was done");
}

/// The attack a seat names in its first main phase is declared without a
/// call when its turn's combat comes and nothing has happened since; the
/// declaration was a call of its own on most of a seat's turns, a quarter
/// of a game's calls (reports/llm-cost.md, phase 3). Something happening in
/// between — the opponent's spell — or a named creature that can no longer
/// attack means the seat is asked, and told why.
#[test]
fn an_attack_named_in_the_main_phase_is_declared_without_a_call() {
    let fake = Fake::new("attack-plan");
    let attackers = |eligible: Vec<u64>| CombatPrompt::ChooseAttackers {
        eligible: eligible.into_iter().map(ObjectId).collect(), must_attack: vec![],
        defending_player: OPP, defending_planeswalkers: vec![],
    };
    let with_board = |v: &mut GameView| {
        v.battlefield.push(perm(30, "Kalonian Tusker", YOU));
        v.battlefield.push(perm(31, "Grizzly Bears", YOU));
    };
    let main = || {
        let (mut v, legal) = main_phase(vec![], false, true);
        with_board(&mut v);
        (v, legal)
    };
    let combat_view = || {
        let mut v = view(3, Step::DeclareAttackers, YOU);
        with_board(&mut v);
        v
    };

    // Forest, nothing else, attack with the Tusker: one call for the turn.
    let mut seat = fake.seat();
    let (v, legal) = main();
    fake.answer(3);
    fake.attack(&[30]);
    seat.choose_action(&v, &legal);
    assert!(reads(&fake.calls()[0], "attack"), "the main phase offers an attack");
    fake.attack(&[]);
    let chosen = seat.choose_combat(&combat_view(), &attackers(vec![30, 31]));
    assert!(matches!(&chosen, Action::DeclareAttackers { attackers, .. }
        if attackers == &vec![(ObjectId(30), OPP)]), "{chosen:?}");
    assert_eq!(fake.calls().len(), 1, "the attack was not a call");

    // The opponent casts something first: the plan is dropped, and the
    // attack is asked.
    let mut seat = fake.seat();
    let (v, legal) = main();
    fake.attack(&[30]);
    seat.choose_action(&v, &legal);
    fake.attack(&[]);
    fake.answer(0);
    let (mut v, legal) = main_phase(vec![stack_item(40, "Lightning Bolt", OPP)], true, false);
    with_board(&mut v);
    seat.choose_action(&v, &legal);
    assert_eq!(fake.calls().len(), 3, "the opponent's spell is asked");
    seat.choose_combat(&combat_view(), &attackers(vec![30, 31]));
    assert_eq!(fake.calls().len(), 4, "and so is the attack");

    // A named creature that can no longer attack: asked, and told why.
    let mut seat = fake.seat();
    let (v, legal) = main();
    fake.answer(3);
    fake.attack(&[30, 31]);
    seat.choose_action(&v, &legal);
    fake.attack(&[]);
    seat.choose_combat(&combat_view(), &attackers(vec![31]));
    assert_eq!(fake.calls().len(), 6);
    let prompt = fake.calls().pop().unwrap();
    assert!(prompt.contains("Your planned attack with Kalonian Tusker (#30), Grizzly Bears (#31) was not declared: \
        Kalonian Tusker (#30) cannot attack now."), "{prompt}");

    // Only an untapped creature that is not summoning-sick is offered.
    let mut seat = fake.seat();
    let (mut v, legal) = main_phase(vec![], false, true);
    let mut sick = perm(32, "Savannah Lions", YOU);
    sick.affected_by_summoning_sickness = true;
    v.battlefield.push(sick);
    seat.choose_action(&v, &legal);
    assert!(!reads(&fake.calls().pop().unwrap(), "attack"));
}

/// #861: a flash blocker cast while the engine passed for the seat (it had
/// nothing to respond with) is gone from the stack by combat, so nothing
/// the seat is shown says it happened — but the opponent's count of stack
/// entries moved. The planned attack is not declared into it; the seat is
/// asked, and told why. The same for the plan's next card.
#[test]
fn what_the_opponent_cast_unseen_stops_the_attack_and_the_plan() {
    let fake = Fake::new("unseen-attack");
    let attackers = CombatPrompt::ChooseAttackers {
        eligible: vec![ObjectId(30)], must_attack: vec![], defending_player: OPP, defending_planeswalkers: vec![],
    };
    let mut seat = fake.seat();
    let (mut v, legal) = main_phase(vec![], false, true);
    v.battlefield.push(perm(30, "Kalonian Tusker", YOU));
    fake.answer(3);
    fake.attack(&[30]);
    seat.choose_action(&v, &legal);
    fake.attack(&[]);
    let mut combat = view(3, Step::DeclareAttackers, YOU);
    combat.battlefield.push(perm(30, "Kalonian Tusker", YOU));
    combat.battlefield.push(perm(59, "Ambush Viper", OPP));
    combat.opponent_stack_puts = 1;
    seat.choose_combat(&combat, &attackers);
    assert_eq!(fake.calls().len(), 2, "the attack is asked");
    let prompt = fake.calls().pop().unwrap();
    assert!(prompt.contains("Your planned attack with Kalonian Tusker (#30) was not declared: \
        the opponent cast or activated something since"), "{prompt}");

    // The plan: Forest, then the Bears, then the Lions; the opponent
    // answers the Bears, unseen.
    let mut seat = fake.seat();
    let (v, legal) = main_phase(vec![], true, true);
    fake.answer(4);
    fake.then(&["Grizzly Bears", "Savannah Lions"]);
    seat.choose_action(&v, &legal);
    fake.then(&[]);
    let (v, legal) = main_phase(vec![], true, false);
    assert!(matches!(seat.choose_action(&v, &legal), Action::CastSpell { object_id: ObjectId(12), .. }));
    let calls = fake.calls().len();
    let (mut v, mut legal) = main_phase(vec![], true, false);
    v.your_hand.retain(|c| c.name != "Grizzly Bears");
    legal.castable_spells.retain(|c| c.name != "Grizzly Bears");
    v.opponent_stack_puts = 1;
    fake.answer(0);
    seat.choose_action(&v, &legal);
    assert_eq!(fake.calls().len(), calls + 1, "the Lions are not cast unasked");
    let prompt = fake.calls().pop().unwrap();
    assert!(prompt.contains("Your plan stopped before Savannah Lions: the opponent cast or activated something since"),
        "{prompt}");
}

/// #862: a prompt the seat's own planned cast raises — its X, its target,
/// its own "may pay" trigger — is asked, and the plan and the attack named
/// with it go on. Dropping them there asked the same attack again at combat.
#[test]
fn the_seats_own_cast_time_prompt_keeps_its_plan_and_attack() {
    let fake = Fake::new("own-prompt");
    let mut seat = fake.seat();
    let (mut v, legal) = main_phase(vec![], true, true);
    v.battlefield.push(perm(30, "Kalonian Tusker", YOU));
    // Rows: 0 Pass, 1 pass-until, 2 Cast Savannah Lions, 3 Cast Grizzly Bears, 4 Play Forest
    fake.answer(4);
    fake.then(&["Grizzly Bears"]);
    fake.attack(&[30]);
    seat.choose_action(&v, &legal);
    fake.then(&[]);
    fake.attack(&[]);
    // The Bears' own prompt — a set to choose, as a target or an X is.
    let own = LegalActions {
        actions: vec![], combat_prompt: None, castable_spells: vec![], activatable_abilities: vec![],
        context: Some("Grizzly Bears: choose a target".to_string()), resolution_prompt: None,
        set_prompt: Some(SetPrompt {
            kind: SetPromptKind::DiscardToHandSize, player: YOU,
            options: vec![ObjectId(13)], min: 1, max: 1,
        }),
        mana_ability_copies: vec![],
        not_again: vec![],
    };
    let (mut v, _) = main_phase(vec![], true, false);
    v.battlefield.push(perm(30, "Kalonian Tusker", YOU));
    seat.choose_action(&v, &own);
    assert_eq!(fake.calls().len(), 2, "the prompt is asked");
    let mut combat = view(3, Step::DeclareAttackers, YOU);
    combat.battlefield.push(perm(30, "Kalonian Tusker", YOU));
    let chosen = seat.choose_combat(&combat, &CombatPrompt::ChooseAttackers {
        eligible: vec![ObjectId(30)], must_attack: vec![], defending_player: OPP, defending_planeswalkers: vec![],
    });
    assert!(matches!(&chosen, Action::DeclareAttackers { attackers, .. } if attackers == &vec![(ObjectId(30), OPP)]),
        "{chosen:?}");
    assert_eq!(fake.calls().len(), 2, "the attack it named is declared as planned");

    // A prompt asked through the menu — its own trigger's "may pay" —
    // after the last planned card, with the pass that ends the plan on.
    use mtg_engine::actions::ResolvedChoice;
    let mut seat = fake.seat();
    let (mut v, legal) = main_phase(vec![], true, true);
    v.battlefield.push(perm(30, "Kalonian Tusker", YOU));
    fake.answer(4);
    fake.then(&["Grizzly Bears"]);
    fake.attack(&[30]);
    seat.choose_action(&v, &legal);
    fake.then(&[]);
    fake.attack(&[]);
    let (mut v, legal) = main_phase(vec![], true, false);
    v.battlefield.push(perm(30, "Kalonian Tusker", YOU));
    assert!(matches!(seat.choose_action(&v, &legal), Action::CastSpell { object_id: ObjectId(12), .. }));
    let calls = fake.calls().len();
    let pay = LegalActions {
        actions: vec![
            Action::ResolveChoice { choice: ResolvedChoice::PayDecision(true) },
            Action::ResolveChoice { choice: ResolvedChoice::PayDecision(false) },
        ],
        combat_prompt: None, castable_spells: vec![], activatable_abilities: vec![],
        context: Some("Grizzly Bears: pay {1} to draw a card?".to_string()),
        resolution_prompt: Some(mtg_engine::state::ResolutionChoiceKind::PayOrNot {
            description: "pay {1} to draw a card?".to_string(), spell_id: ObjectId(12),
            source_spell_id: ObjectId(12), cost: mtg_engine::types::ManaCost::free(),
        }),
        set_prompt: None,
        mana_ability_copies: vec![],
        not_again: vec![],
    };
    fake.answer(1);
    seat.choose_action(&v, &pay);
    assert_eq!(fake.calls().len(), calls + 1, "the may-pay is asked");
    let chosen = seat.choose_combat(&combat, &CombatPrompt::ChooseAttackers {
        eligible: vec![ObjectId(30)], must_attack: vec![], defending_player: OPP, defending_planeswalkers: vec![],
    });
    assert!(matches!(&chosen, Action::DeclareAttackers { .. }), "{chosen:?}");
    assert_eq!(fake.calls().len(), calls + 1, "and the attack it named is still declared as planned");
}

/// The stop line quotes the prompt that ended the pass, into the seat's
/// next prompt, and it quoted the engine's context raw where the prompt's
/// own context line is in the seat's words: an engine `p1` reached a seat
/// that is never told who p1 is (#834's review, #465's leak).
#[test]
fn a_stop_line_quotes_the_prompt_in_the_seats_words() {
    let fake = Fake::new("stopwords");
    let theirs = LegalActions {
        actions: vec![],
        combat_prompt: None,
        castable_spells: vec![],
        activatable_abilities: vec![],
        context: Some("RESPOND TO p1's Brimstone Volley".to_string()),
        resolution_prompt: None,
        set_prompt: Some(SetPrompt {
            kind: SetPromptKind::DiscardToHandSize, player: YOU,
            options: vec![ObjectId(10), ObjectId(12)], min: 1, max: 1,
        }),
        mana_ability_copies: vec![],
        not_again: vec![],
    };
    let mut v = view(3, Step::Cleanup, YOU);
    v.your_hand.push(card(12, "Grizzly Bears", vec![CardType::Creature], ""));
    v.opponent_stack_puts = 1;
    let mut seat = engaged_on_own_turn(&fake);
    seat.choose_action(&v, &theirs);
    let line = stop_line(&fake);
    assert!(line.contains("asked something else: RESPOND TO opp's Brimstone Volley"), "{line}");
}
