//! Rules of the first part of the Comprehensive Rules in force (sections
//! 100 to 122, effective November 6, 2026) that no other test plays, each
//! through the engine's own game loop, as in `rules_in_force_1.rs`. An
//! `every_` test plays each combination of what its rule ranges over and
//! counts them.

mod common;
#[path = "common/every.rs"]
mod every;
use common::*;
use every::every;
use mtg_engine::actions::{Action, ResolvedChoice, Target};
use mtg_engine::cards::CardRegistry;
use mtg_engine::engine::{self, Decklist, GameConfig, LegalActions};
use mtg_engine::funding::FundingResponse;
use mtg_engine::state::{AwaitingAction, GameResult, ResolutionChoiceKind};
use mtg_engine::types::*;
use mtg_engine::view::GameView;

/// A game played one decision at a time through the engine's loop.
#[derive(Clone)]
struct Game {
    state: GameState,
    reg: std::rc::Rc<CardRegistry>,
}

impl Game {
    fn new(reg: &std::rc::Rc<CardRegistry>, step: Step, active: PlayerId) -> Self {
        let mut state = game_at_step(step, active);
        state.observe_every_submit = true;
        Self { state, reg: reg.clone() }
    }
    fn put(&mut self, name: &str, who: PlayerId) -> ObjectId {
        named_permanent(&mut self.state, &self.reg, name, who)
    }
    fn lands(&mut self, name: &str, who: PlayerId, n: usize) {
        for _ in 0..n { self.put(name, who); }
    }
    fn hand(&mut self, name: &str, who: PlayerId) -> ObjectId {
        spell_in_hand(&mut self.state, &self.reg, name, who)
    }
    fn library(&mut self, name: &str, who: PlayerId, n: usize) -> Vec<ObjectId> {
        stock_library_with(&mut self.state, &self.reg, who, name, n)
    }
    fn graveyard(&mut self, name: &str, who: PlayerId) -> ObjectId {
        named_card_in_graveyard(&mut self.state, &self.reg, name, who)
    }

    /// Setup done: nothing that placing the board queued is an event of the game.
    fn start(&mut self) {
        self.state.forget_events();
        self.state.pending_triggers.clear();
        self.state.creature_died_this_turn = false;
        engine::resume_game_loop(&mut self.state, &self.reg, |_, _, _| Action::AbandonGame);
    }

    /// `who` takes `action`, which must be offered to them now; the loop then
    /// runs to the next decision.
    fn act(&mut self, who: PlayerId, action: &Action) {
        let mut played = false;
        engine::resume_game_loop(&mut self.state, &self.reg, |s, p, legal| {
            if played { return Action::AbandonGame; }
            assert_eq!(p, who, "p{} is asked, not p{}, for {action:?}; awaiting {:?}",
                p.0, who.0, s.awaiting_action);
            assert!(legal.permits(action), "not offered to p{}: {action:?}; offered {:?}",
                p.0, legal.actions);
            played = true;
            action.clone()
        });
        assert!(played, "nobody was asked");
    }

    fn legal(&self) -> LegalActions { engine::legal_actions(&self.state, &self.reg) }
    fn over(&self) -> bool { self.state.result.is_some() }
    fn winner(&self) -> Option<PlayerId> {
        match self.state.result { Some(GameResult::Winner(p)) => Some(p), _ => None }
    }
    fn holder(&self) -> PlayerId {
        assert!(self.state.awaiting_action.is_none(), "a prompt is open: {:?}", self.state.awaiting_action);
        self.state.priority_player.expect("someone has priority")
    }
    fn pass(&mut self) { let p = self.holder(); self.act(p, &Action::PassPriority); }
    fn give_priority(&mut self, who: PlayerId) {
        if self.holder() != who { self.pass(); }
        assert_eq!(self.holder(), who);
    }
    /// Both players pass: the top of the stack resolves (up to its first question).
    fn resolve_top(&mut self) {
        assert!(!self.state.stack.is_empty(), "nothing to resolve\n{}", self.log());
        self.pass();
        if self.state.awaiting_action.is_none() && !self.over() { self.pass(); }
    }
    /// Resolve until the stack is empty, a question is asked or the game is over.
    fn resolve_all(&mut self) {
        while !self.over() && self.state.awaiting_action.is_none() && !self.state.stack.is_empty() {
            self.resolve_top();
        }
    }

    fn cast(&mut self, who: PlayerId, spell: ObjectId, targets: &[Target]) {
        self.give_priority(who);
        let legal = self.legal();
        let action = legal.actions.iter().find(|a| matches!(a,
            Action::CastSpell { object_id, targets: t, .. } if *object_id == spell && t.as_slice() == targets))
            .unwrap_or_else(|| panic!("{} at {targets:?} is not offered; offered {:?}",
                self.state.obj_name(spell), legal.actions)).clone();
        self.act(who, &action);
    }
    /// `spell`, cast with no target by sacrificing `fodder`, if it asks for one.
    fn cast_sacrificing(&mut self, who: PlayerId, spell: ObjectId, fodder: Option<ObjectId>) {
        self.give_priority(who);
        let action = self.legal().actions.iter()
            .find(|a| matches!(a, Action::CastSpell { object_id, sacrifice, .. } if *object_id == spell && *sacrifice == fodder))
            .unwrap_or_else(|| panic!("{} is not offered", self.state.obj_name(spell))).clone();
        self.act(who, &action);
    }
    fn activate(&mut self, who: PlayerId, source: ObjectId, targets: &[Target]) {
        self.give_priority(who);
        let action = self.legal().actions.iter().find(|a| match a {
            Action::ActivateAbility { object_id, targets: t, .. }
            | Action::ActivateLoyaltyAbility { object_id, targets: t, .. } =>
                *object_id == source && t.as_slice() == targets,
            _ => false,
        }).cloned().unwrap_or_else(|| panic!("no ability of {} at {targets:?}; offered {:?}",
            self.state.obj_name(source), self.legal().actions));
        self.act(who, &action);
    }

    fn prompt(&self) -> (PlayerId, ResolutionChoiceKind) {
        match &self.state.awaiting_action {
            Some(AwaitingAction::ResolutionChoice { player, choice, .. }) => (*player, choice.clone()),
            other => panic!("expected a question, got {other:?}\n{}", self.log()),
        }
    }
    fn answer(&mut self, choice: ResolvedChoice) {
        let (who, _) = self.prompt();
        self.act(who, &Action::ResolveChoice { choice });
    }
    /// The objects the open question offers.
    fn options(&self) -> Vec<ObjectId> {
        match self.prompt().1 {
            ResolutionChoiceKind::ChooseTarget { options, .. } => options.iter()
                .map(|t| match t { Target::Object(id) => *id, _ => panic!("{t:?}") }).collect(),
            ResolutionChoiceKind::ChooseCardFromHand { cards, .. } => cards,
            other => panic!("expected objects to choose from, got {other:?}"),
        }
    }
    fn choose(&mut self, target: ObjectId) {
        assert!(self.options().contains(&target), "{target:?} is not offered");
        self.answer(ResolvedChoice::ChosenTarget(Some(Target::Object(target))));
    }

    fn zone(&self, id: ObjectId) -> Option<Zone> { self.state.get_object(id).map(|o| o.zone) }
    fn life(&self, who: PlayerId) -> i32 { self.state.get_player(who).life }
    fn power(&self, id: ObjectId) -> i32 { self.state.effective_power(id, &self.reg).unwrap() }
    fn name(&self, id: ObjectId) -> String { self.state.name_of(id, &self.reg) }
    fn view(&self, who: PlayerId) -> GameView { GameView::for_player(&self.state, who, &self.reg) }
    fn log(&self) -> String {
        self.state.game_log.iter().rev().take(40).rev().map(|e| e.message.clone()).collect::<Vec<_>>().join("\n")
    }
}

fn cards() -> std::rc::Rc<CardRegistry> { std::rc::Rc::new(registry()) }
fn obj(id: ObjectId) -> Target { Target::Object(id) }
fn other(p: PlayerId) -> PlayerId { if p == P0 { P1 } else { P0 } }

// ------------------------------------------------------------- 101.4: APNAP

/// CR 101.4: the active player makes any choices required, then the next
/// player in turn order, and then the actions happen simultaneously. CR
/// 101.4b: "A player knows the choices made by the previous players when
/// making their choice, except as specified in 101.4a."
///
/// Divine Reckoning ("Each player chooses a creature they control. Destroy
/// the rest."), for each player active, each of none to three creatures
/// under each player, and each creature either may keep.
#[test]
fn every_divine_reckoning_asks_the_active_player_first_and_shows_the_other_what_they_kept() {
    let reg = cards();
    let mut games = 0;
    for active in [P0, P1] {
        for (mine, theirs) in (0..=3).flat_map(|a| (0..=3).map(move |b| (a, b))) {
            for (i, j) in (0..mine.max(1)).flat_map(|i| (0..theirs.max(1)).map(move |j| (i, j))) {
                games += 1;
                let mut g = Game::new(&reg, Step::PrecombatMain, active);
                let reckoning = g.hand("Divine Reckoning", active);
                g.lands("Plains", active, 4);
                let first: Vec<ObjectId> = (0..mine).map(|_| g.put("Grizzly Bears", active)).collect();
                let second: Vec<ObjectId> = (0..theirs).map(|_| g.put("Walking Corpse", other(active))).collect();
                g.start();
                g.cast(active, reckoning, &[]);
                g.resolve_top();
                let whole = |g: &Game| assert!(first.iter().chain(&second).all(|&c| g.zone(c) == Some(Zone::Battlefield)),
                    "nothing happens before the last choice\n{}", g.log());
                if mine > 1 {
                    assert_eq!((g.prompt().0, g.options()), (active, first.clone()), "the active player first");
                    whole(&g);
                    g.choose(first[i]);
                }
                if theirs > 1 {
                    assert_eq!((g.prompt().0, g.options()), (other(active), second.clone()), "then the other");
                    whole(&g);
                    if mine > 0 {
                        let kept = format!("keeps {}", g.state.obj_name(first[i]));
                        assert!(g.view(other(active)).display_log.iter().any(|l| l.contains(&kept)),
                            "the second player sees what the first kept ({kept}):\n{}", g.log());
                    }
                    g.choose(second[j]);
                }
                assert!(g.state.awaiting_action.is_none(), "{:?}", g.state.awaiting_action);
                for (group, kept) in [(&first, i), (&second, j)] {
                    for (n, &c) in group.iter().enumerate() {
                        assert_eq!(g.zone(c), Some(if n == kept { Zone::Battlefield } else { Zone::Graveyard }), "{}", g.log());
                    }
                }
            }
        }
    }
    // Per active player, for a and b in 0..=3: max(a,1) * max(b,1) games, (1+1+2+3)^2.
    assert_eq!(games, 2 * 7 * 7);
}

/// CR 101.4a: "If an effect has each player choose a card in a hidden zone,
/// such as their hand or library, those cards may remain face down as
/// they're chosen." The engine does not show them. Liliana of the Veil's +1 ("Each player discards a card."), for each player active and
/// each pair of hands of none to three cards: whatever the first player
/// chose, the second is shown the very same view and the very same question,
/// and no card has moved before the second has answered.
#[test]
fn every_liliana_discard_hides_the_first_players_card_from_the_second() {
    let reg = cards();
    let names = ["Grizzly Bears", "Walking Corpse", "Lightning Bolt"];
    let mut games = 0;
    for active in [P0, P1] {
        for (mine, theirs) in (0..=3).flat_map(|a| (0..=3).map(move |b| (a, b))) {
            let mut shown = None;
            for (i, j) in (0..mine.max(1)).flat_map(|i| (0..theirs.max(1)).map(move |j| (i, j))) {
                games += 1;
                let mut g = Game::new(&reg, Step::PrecombatMain, active);
                let liliana = g.put("Liliana of the Veil", active);
                let first: Vec<ObjectId> = names[..mine].iter().map(|n| g.hand(n, active)).collect();
                let second: Vec<ObjectId> = names[..theirs].iter().map(|n| g.hand(n, other(active))).collect();
                g.start();
                g.activate(active, liliana, &[]);
                g.resolve_top();
                let held = |g: &Game| assert!(first.iter().chain(&second).all(|&c| g.zone(c) == Some(Zone::Hand)),
                    "no card is discarded before the last choice\n{}", g.log());
                if mine > 1 {
                    assert_eq!((g.prompt().0, g.options()), (active, first.clone()), "the active player first");
                    held(&g);
                    g.answer(ResolvedChoice::ChosenCard(first[i]));
                }
                if theirs > 1 {
                    assert_eq!((g.prompt().0, g.options()), (other(active), second.clone()), "then the other");
                    held(&g);
                    // As values: a view holds maps, which print in any order.
                    let seen = (serde_json::to_value(g.view(other(active))).unwrap(),
                        serde_json::to_value(g.legal()).unwrap());
                    assert_eq!(shown.get_or_insert_with(|| seen.clone()), &seen,
                        "what the second player is shown depends on the card the first chose");
                    g.answer(ResolvedChoice::ChosenCard(second[j]));
                }
                assert!(g.state.awaiting_action.is_none(), "{:?}", g.state.awaiting_action);
                for (group, gone) in [(&first, i), (&second, j)] {
                    for (n, &c) in group.iter().enumerate() {
                        assert_eq!(g.zone(c), Some(if n == gone { Zone::Graveyard } else { Zone::Hand }), "{}", g.log());
                    }
                }
            }
        }
    }
    assert_eq!(games, 2 * 7 * 7);
}

/// CR 101.4c: "If a player would make more than one choice at the same time,
/// the player makes the choices in the order specified. If no order is
/// specified, the player chooses the order." Grimoire of the Dead returns
/// two Evil Twins at once, and one player chooses for both. The engine asks
/// in an order of its own; this shows that the order takes nothing away:
/// every pair of answers is open, neither Twin is offered the other or a
/// creature coming with them, and each enters as what was chosen for it.
#[test]
fn every_pair_of_copies_is_open_to_two_twins_returned_at_once() {
    let reg = cards();
    let mut games = 0;
    for (i, j) in (0..4).flat_map(|i| (0..4).map(move |j| (i, j))) {
        games += 1;
        let mut g = Game::new(&reg, Step::PrecombatMain, P0);
        let grimoire = g.put("Grimoire of the Dead", P0);
        g.state.add_counters(grimoire, CounterType::Study, 3);
        let models = ["Grizzly Bears", "Walking Corpse", "Moon Heron"].map(|n| g.put(n, P1));
        let twins = [g.graveyard("Evil Twin", P0), g.graveyard("Evil Twin", P1)];
        let boar = g.graveyard("Riot Devils", P1);
        g.start();
        let raise = g.legal().actions.iter().find(|a| matches!(a,
            Action::ActivateAbility { object_id, ability_index: 1, .. } if *object_id == grimoire)).unwrap().clone();
        g.act(P0, &raise);
        g.resolve_top();
        for (n, pick) in [i, j].into_iter().enumerate() {
            assert_eq!((g.prompt().0, g.options()), (P0, models.to_vec()), "choice {n}");
            assert!(twins.iter().chain([&boar]).all(|&c| g.zone(c) == Some(Zone::Graveyard)), "they enter together");
            g.answer(ResolvedChoice::ChosenTarget(models.get(pick).map(|&m| obj(m))));
        }
        assert_eq!(g.zone(boar), Some(Zone::Battlefield));
        for (twin, pick) in twins.into_iter().zip([i, j]) {
            match models.get(pick) {
                Some(&m) => assert_eq!((g.zone(twin), g.name(twin)), (Some(Zone::Battlefield), g.name(m)), "{}", g.log()),
                None => assert_eq!(g.zone(twin), Some(Zone::Graveyard), "a 0/0 that copied nothing died"),
            }
        }
    }
    assert_eq!(games, 16);
}

// ---------------------------------------- 103: who begins, life, first turn

/// CR 103.1, 103.4, 103.8, 103.8a, 119.1: the player named to begin takes
/// turn 1, each player begins at the starting life total, and the first draw
/// of the game is the second player's. For each player beginning, each
/// number of mulligans, none to seven, that each player may take (CR 103.5),
/// and starting life totals of 20 and others.
#[test]
fn every_start_gives_each_player_their_life_and_the_named_one_the_first_turn() {
    let reg = cards();
    let deck = Decklist { entries: vec![("Forest".into(), 40)] };
    let mut games = 0;
    for starter in [P0, P1] {
        for (m0, m1) in (0..=7).flat_map(|a| (0..=7).map(move |b| (a, b))) {
            let starting_life = [20, 1, 30, 40][(m0 + m1) % 4];
            games += 1;
            let mut s = engine::setup_game(&GameConfig {
                player_names: vec!["P0".into(), "P1".into()],
                decklists: vec![deck.clone(), deck.clone()],
                starting_life,
                starting_player: Some(starter),
                rng_seed: Some(7),
            }, &reg);
            s.observe_every_submit = true;
            let mulligans = [m0, m1];
            let hand = |s: &GameState, p: PlayerId| s.objects_in_zone(Zone::Hand, p).len();
            let life = |s: &GameState| [s.get_player(P0).life, s.get_player(P1).life];
            assert_eq!(life(&s), [starting_life; 2]);
            let mut first_asked = None;
            let mut turns: Vec<(u32, PlayerId)> = Vec::new();
            engine::run_game_loop(&mut s, &reg, |s, p, legal| {
                first_asked.get_or_insert(p);
                if s.turn_number > 0 && turns.last() != Some(&(s.turn_number, s.active_player))
                    && !matches!(s.awaiting_action, Some(AwaitingAction::MulliganDecision { .. } | AwaitingAction::BottomAfterMulligan { .. }))
                {
                    if turns.is_empty() {
                        assert_eq!(life(s), [starting_life; 2], "each begins at the starting life total");
                        assert_eq!([hand(s, P0), hand(s, P1)], mulligans.map(|m| 7 - m), "the opening hands");
                        assert_eq!(s.step, Step::Upkeep, "the first a player is asked in turn 1");
                    }
                    turns.push((s.turn_number, s.active_player));
                }
                if s.turn_number == 1 && s.step == Step::PrecombatMain {
                    assert_eq!(hand(s, starter), 7 - mulligans[usize::from(starter.0)], "the first draw is skipped");
                }
                if s.turn_number == 2 && s.step == Step::PrecombatMain {
                    let second = other(starter);
                    assert_eq!(hand(s, second), 8 - mulligans[usize::from(second.0)], "the second player draws");
                    return Action::AbandonGame;
                }
                match &s.awaiting_action {
                    Some(AwaitingAction::MulliganDecision { player }) =>
                        if (s.get_player(*player).mulligan_count as usize) < mulligans[usize::from(player.0)] {
                            Action::MulliganMull
                        } else { Action::MulliganKeep },
                    Some(AwaitingAction::BottomAfterMulligan { .. }) => {
                        let set = legal.set_prompt.as_ref().unwrap();
                        set.answer(set.options.iter().copied().take(set.min).collect())
                    }
                    Some(AwaitingAction::DeclareAttackers) =>
                        Action::DeclareAttackers { attackers: vec![], planeswalker_attacks: vec![] },
                    Some(other) => panic!("{other:?}"),
                    None => Action::PassPriority,
                }
            });
            assert_eq!(first_asked, Some(starter), "the first to declare a mulligan (CR 103.5)");
            assert_eq!(turns, [(1, starter), (2, other(starter))]);
        }
    }
    assert_eq!(games, 2 * 8 * 8);
}

// --------------------------------------------------- 104: losing, conceding

/// CR 104.3b, 119.6: "If a player's life total is 0 or less, that player
/// loses the game the next time a player would receive priority." Lightning
/// Bolt cast by either player at either, for every life total from 1 to 7.
#[test]
fn every_bolted_player_has_lost_exactly_when_their_life_is_none() {
    let reg = cards();
    let mut games = 0;
    for (caster, target) in [(P0, P0), (P0, P1), (P1, P0), (P1, P1)] {
        for life in 1..=7 {
            games += 1;
            let mut g = Game::new(&reg, Step::PrecombatMain, P0);
            let bolt = g.hand("Lightning Bolt", caster);
            g.put("Mountain", caster);
            g.state.get_player_mut(target).life = life;
            g.start();
            g.cast(caster, bolt, &[Target::Player(target)]);
            assert!(!g.over());
            g.resolve_top();
            assert_eq!(g.life(target), life - 3);
            assert_eq!((g.over(), g.winner()), if life <= 3 { (true, Some(other(target))) } else { (false, None) },
                "life {life}\n{}", g.log());
        }
    }
    assert_eq!(games, 28);
}

/// A game at each kind of question the engine asks (every `AwaitingAction`),
/// asked of each player.
fn questions(reg: &std::rc::Rc<CardRegistry>) -> Vec<(&'static str, PlayerId, Game)> {
    let mut out = Vec::new();
    for who in [P0, P1] {
        let deck = Decklist { entries: vec![("Forest".into(), 40)] };
        let state = engine::setup_game(&GameConfig {
            player_names: vec!["P0".into(), "P1".into()],
            decklists: vec![deck.clone(), deck],
            starting_life: 20, starting_player: Some(who), rng_seed: Some(7),
        }, reg);
        let mut g = Game { state, reg: reg.clone() };
        g.state.observe_every_submit = true;
        engine::run_game_loop(&mut g.state, reg, |_, _, _| Action::AbandonGame);
        out.push(("a mulligan", who, g.clone()));
        g.act(who, &Action::MulliganMull);
        g.act(other(who), &Action::MulliganKeep);
        out.push(("cards to put on the bottom", who, g));

        let mut g = Game::new(reg, Step::PrecombatMain, who);
        g.start();
        out.push(("priority in their own turn", who, g.clone()));
        g.pass();
        out.push(("priority in the other's turn", other(who), g));

        let mut g = Game::new(reg, Step::BeginCombat, who);
        let bears = g.put("Grizzly Bears", who);
        g.put("Grizzly Bears", other(who));
        g.start();
        g.pass();
        g.pass();
        out.push(("attackers", who, g.clone()));
        g.act(who, &Action::DeclareAttackers { attackers: vec![(bears, other(who))], planeswalker_attacks: vec![] });
        g.pass();
        g.pass();
        out.push(("blockers", other(who), g));

        let mut g = Game::new(reg, Step::EndStep, who);
        for _ in 0..8 { g.hand("Forest", who); }
        g.start();
        g.pass();
        g.pass();
        out.push(("a discard to hand size", who, g));

        let mut g = Game::new(reg, Step::PrecombatMain, other(who));
        let liliana = g.put("Liliana of the Veil", other(who));
        g.hand("Forest", who);
        g.hand("Island", who);
        g.start();
        g.activate(other(who), liliana, &[]);
        g.resolve_top();
        out.push(("a choice as an ability resolves", who, g));
    }
    out
}

/// CR 104.3a: "A player can concede the game at any time. A player who
/// concedes leaves the game immediately. That player loses the game." At
/// each kind of question the engine asks, of each player: a concede ends the
/// game there, the other player has won, and nobody is asked again. So does
/// the other player's, whom nothing is asked.
#[test]
fn every_kind_of_question_takes_a_concede_that_ends_the_game_there() {
    let mut kinds = std::collections::BTreeSet::new();
    for (what, who, g) in questions(&cards()) {
        kinds.insert(match &g.state.awaiting_action {
            None => "priority",
            Some(AwaitingAction::DeclareAttackers) => "attackers",
            Some(AwaitingAction::DeclareBlockers { .. }) => "blockers",
            Some(AwaitingAction::DiscardToHandSize { .. }) => "discard",
            Some(AwaitingAction::ResolutionChoice { .. }) => "resolution",
            Some(AwaitingAction::MulliganDecision { .. }) => "mulligan",
            Some(AwaitingAction::BottomAfterMulligan { .. }) => "bottom",
        });
        for (concede, by) in [(Action::Concede, who), (Action::PlayerConcedes { player: who }, who),
            (Action::PlayerConcedes { player: other(who) }, other(who))]
        {
            let mut g = g.clone();
            let mut asked = Vec::new();
            engine::resume_game_loop(&mut g.state, &g.reg, |_, p, legal| {
                asked.push(p);
                assert!(legal.permits(&concede), "{what}: {concede:?} not admitted");
                concede.clone()
            });
            assert_eq!(asked, [who], "{what}: one question, of p{}", who.0);
            assert_eq!(g.winner(), Some(other(by)), "{what}: p{} conceded\n{}", by.0, g.log());
        }
    }
    assert_eq!(kinds.len(), 7, "every AwaitingAction, and priority: {kinds:?}");
}

/// CR 104.3a: "at any time". The loop asks a player who can do nothing
/// nothing at all, unless it is told to (`observe_every_submit`), so while
/// the other player decides through a whole turn there is no question at which
/// they could concede. They need none: at each question of the other's, all
/// through that turn, their concede is taken and the other has won.
#[test]
fn a_player_with_nothing_to_do_can_concede_all_through_the_others_turn() {
    let reg = cards();
    // P1's turn, each of its questions answered with nothing, and the game at each.
    let turn = |observe: bool| {
        let mut g = Game::new(&reg, Step::Upkeep, P1);
        for p in [P0, P1] { g.library("Forest", p, 5); }
        for _ in 0..2 { g.hand("Forest", P1); }
        g.start();
        g.state.observe_every_submit = observe;
        let mut asked = Vec::new();
        engine::resume_game_loop(&mut g.state, &g.reg, |s, p, _| {
            if s.active_player == P0 { return Action::AbandonGame; }
            asked.push((p, s.clone()));
            match s.awaiting_action {
                None => Action::PassPriority,
                Some(AwaitingAction::DeclareAttackers) =>
                    Action::DeclareAttackers { attackers: vec![], planeswalker_attacks: vec![] },
                ref other => panic!("{other:?}"),
            }
        });
        asked
    };
    let asked = turn(false);
    assert!(asked.iter().all(|(p, _)| *p == P1), "p0 is asked nothing in p1's turn");
    assert!(asked.len() > 1, "p1 is");
    for (_, state) in &asked {
        let mut state = state.clone();
        engine::resume_game_loop(&mut state, &reg, |_, p, _| {
            assert_eq!(p, P1);
            Action::PlayerConcedes { player: P0 }
        });
        assert!(matches!(state.result, Some(GameResult::Winner(P1))), "at {:?}: {:?}", state.step, state.result);
    }
    assert!(turn(true).iter().any(|(p, _)| *p == P0), "and with every pass shown p0 is asked too");
}

// ---------------------------------------------- 106.4: mana that is left over

/// CR 106.4a: "If any mana remains in a player's mana pool after mana is
/// spent to pay a cost, that player announces what mana is still there."
/// CR 106.4b: "If a player passes priority (see rule 117) while there is mana
/// in their mana pool, that player announces what mana is there." The announcement is what
/// the other player is shown when they are next asked. For either player,
/// one to four Mountains tapped for mana, and a Lightning Bolt cast or not.
#[test]
fn every_mana_left_in_a_pool_is_shown_to_the_other_player() {
    let reg = cards();
    let mut games = 0;
    for who in [P0, P1] {
        for (tapped, spent) in (1..=4_u32).flat_map(|n| [(n, 0), (n, 1)]) {
            games += 1;
            let mut g = Game::new(&reg, Step::PrecombatMain, who);
            let bolt = g.hand("Lightning Bolt", who);
            let mountains: Vec<ObjectId> = (0..tapped).map(|_| g.put("Mountain", who)).collect();
            g.start();
            for m in mountains {
                g.act(who, &Action::ActivateManaAbility { object_id: m, ability_index: 0 });
            }
            if spent == 1 { g.cast(who, bolt, &[Target::Player(other(who))]); }
            let shown = |g: &Game| {
                let pool = &g.view(other(who)).opponents[0].mana_pool;
                (pool.get(ManaType::Red), pool.total())
            };
            assert_eq!(shown(&g), (tapped - spent, tapped - spent), "after the payment (106.4a)");
            g.pass();
            assert_eq!(g.holder(), other(who), "the other player is asked next");
            assert_eq!(shown(&g), (tapped - spent, tapped - spent), "after the pass (106.4b)");
        }
    }
    assert_eq!(games, 16);
}

// ------------------------------------------------------------- 107.3: X

/// CR 107.3j: "If an object gains an ability, the value of X within that
/// ability is the value defined by that ability, or 0 if that ability
/// doesn't define a value of X. ... This may occur with ability-adding
/// effects, text-changing effects, or copy effects." What becomes a copy of
/// Mikaeus, the Lunarch ("Mikaeus enters with X +1/+1 counters on it.") was
/// cast for no X: it enters with no counter, a 0/0, and dies. Each way the
/// pool copies a creature: Evil Twin of either player's, Cackling
/// Counterpart of one's own, and Back from the Brink of the card, whose own
/// {X} is paid as 0 (its ruling), for either player, the Mikaeus copied
/// having one to three counters of his own.
#[test]
fn every_copy_of_mikaeus_enters_with_an_x_of_none() {
    let reg = cards();
    let mut games = 0;
    for who in [P0, P1] {
        for (way, his, counters) in [("Evil Twin", who), ("Evil Twin", other(who)), ("Cackling Counterpart", who), ("Back from the Brink", who)]
            .into_iter().flat_map(|(w, h)| (1..=3).map(move |c| (w, h, c)))
        {
            games += 1;
            let mut g = Game::new(&reg, Step::PrecombatMain, who);
            let brink = way == "Back from the Brink";
            let mikaeus = if brink { g.graveyard("Mikaeus, the Lunarch", who) } else { g.put("Mikaeus, the Lunarch", his) };
            if !brink { g.state.add_counters(mikaeus, CounterType::PlusOnePlusOne, counters); }
            let source = if brink { g.put(way, who) } else { g.hand(way, who) };
            g.lands(if brink { "Plains" } else { "Island" }, who, 4);
            g.lands("Swamp", who, 1);
            g.start();
            let before = g.state.all_objects_in_zone(Zone::Battlefield).len();
            match way {
                "Evil Twin" => g.cast(who, source, &[]),
                "Cackling Counterpart" => g.cast(who, source, &[obj(mikaeus)]),
                _ => {
                    let row = g.legal().actions.iter()
                        .find(|a| matches!(a, Action::ActivateAbility { object_id, .. } if *object_id == source)).unwrap().clone();
                    g.act(who, &row);
                    assert!(g.state.awaiting_action.is_none(), "no X is asked for: {:?}", g.state.awaiting_action);
                    assert_eq!(g.state.all_objects_in_zone(Zone::Battlefield).iter().filter(|o| o.tapped).count(), 1, "{{W}} alone");
                }
            }
            g.resolve_top();
            // What the Twin copies; then which of two legends of one name to keep.
            if way == "Evil Twin" { g.choose(mikaeus); }
            if g.state.awaiting_action.is_some() { g.choose(mikaeus); }
            if brink {
                assert_eq!(g.zone(mikaeus), Some(Zone::Exile), "{}", g.log());
            } else {
                assert_eq!((g.zone(mikaeus), g.power(mikaeus)), (Some(Zone::Battlefield), counters as i32), "{}", g.log());
            }
            assert_eq!(g.state.all_objects_in_zone(Zone::Battlefield).len(), before, "the copy, a 0/0, is gone\n{}", g.log());
            if way == "Evil Twin" { assert_eq!(g.zone(source), Some(Zone::Graveyard), "{}", g.log()); }
        }
    }
    assert_eq!(games, 2 * 4 * 3);
}

/// CR 107.3k: "the value of X for that ability is independent of any other
/// values of X chosen for that object or for other instances of abilities of
/// that object". Two Kessig Wolf Runs
/// ("{X}{R}{G}, {T}: Target creature gets +X/+0"), the second activated in
/// response to the first, for every X from none to three each, at one
/// creature and at two.
#[test]
fn every_pair_of_wolf_runs_gives_each_its_own_x() {
    let reg = cards();
    let mut games = 0;
    for (x1, x2) in (0..=3).flat_map(|a| (0..=3).map(move |b| (a, b))) {
        for same in [true, false] {
            games += 1;
            let mut g = Game::new(&reg, Step::PrecombatMain, P0);
            let runs = [g.put("Kessig Wolf Run", P0), g.put("Kessig Wolf Run", P0)];
            g.lands("Mountain", P0, 8);
            g.lands("Forest", P0, 2);
            let bears = g.put("Grizzly Bears", P0);
            let corpse = g.put("Walking Corpse", P1);
            let targets = [bears, if same { bears } else { corpse }];
            g.start();
            for ((run, target), x) in runs.into_iter().zip(targets).zip([x1, x2]) {
                g.activate(P0, run, &[obj(target)]);
                let ResolutionChoiceKind::ChooseXFunding { options, .. } = g.prompt().1 else { panic!() };
                assert!(options.max_x >= x, "{options:?}");
                let mut r = FundingResponse::default();
                if x > 0 { r.taps.insert("Mountain".into(), x); }
                g.answer(ResolvedChoice::XFunding(r));
            }
            let gained = |g: &Game| [bears, corpse].map(|c| g.power(c) - 2);
            assert_eq!((g.state.stack.len(), gained(&g)), (2, [0, 0]));
            let (x1, x2) = (x1 as i32, x2 as i32);
            g.resolve_top();
            assert_eq!(gained(&g), if same { [x2, 0] } else { [0, x2] }, "the second resolves first\n{}", g.log());
            g.resolve_top();
            assert_eq!(gained(&g), if same { [x1 + x2, 0] } else { [x1, x2] }, "then the first\n{}", g.log());
        }
    }
    assert_eq!(games, 32);
}

// ------------------------------------------------------------ 111.8: tokens

/// CR 111.8: "A token that has left the battlefield can't move to another
/// zone or come back onto the battlefield. If such a token would change
/// zones, it remains in its current zone instead." A token copy of
/// Mirror-Mad Phantasm is shuffled into its owner's library by its own
/// ability and revealed with the rest of it. The cards go to the graveyard;
/// the token stays in the library and ceases to exist. An Undead Alchemist
/// opposite ("Whenever a creature card is put into an opponent's graveyard
/// from their library ...") sees no creature card there.
#[test]
fn a_token_revealed_from_a_library_does_not_go_to_the_graveyard() {
    let reg = cards();
    // Control: the library's one creature card is what the Alchemist sees.
    for (with_bears, zombies) in [(false, 0), (true, 1)] {
        let mut g = Game::new(&reg, Step::PrecombatMain, P0);
        let phantasm = g.put("Mirror-Mad Phantasm", P0);
        g.put("Undead Alchemist", P1);
        let counterpart = g.hand("Cackling Counterpart", P0);
        g.lands("Island", P0, 5);
        let mut library = g.library("Forest", P0, 3);
        if with_bears { library.extend(g.library("Grizzly Bears", P0, 1)); }
        g.library("Forest", P1, 3);
        g.start();
        g.cast(P0, counterpart, &[obj(phantasm)]);
        g.resolve_all();
        let token = g.state.all_objects_in_zone(Zone::Battlefield).iter().find(|o| o.is_token).map(|o| o.id)
            .expect("the token copy");
        assert_eq!(g.name(token), "Mirror-Mad Phantasm");
        g.activate(P0, token, &[]);
        let lines = g.state.game_log.len();
        g.resolve_all();
        let log = g.state.game_log[lines..].iter().map(|e| e.message.clone()).collect::<Vec<_>>().join("\n");
        let made = g.state.all_objects_in_zone(Zone::Battlefield).iter().filter(|o| o.is_token && o.controller == P1).count();
        assert_eq!(made, zombies, "one Zombie for each creature card put into the graveyard:\n{log}");
        assert!(g.zone(token).is_none(), "the token has ceased to exist");
        assert_eq!(g.zone(phantasm), Some(Zone::Battlefield), "the real one never left");
        assert!(library[..3].iter().all(|&c| g.zone(c) == Some(Zone::Graveyard)), "every card revealed is in the graveyard:\n{log}");
        assert!(g.state.get_player(P0).library_order.is_empty());
        let said = log.lines().find(|l| l.contains("not found")).expect("the reveal is told");
        assert!(said.contains(&format!("the {} cards revealed", library.len())), "the token is no card revealed: {said}");
    }
}

// ------------------------------------------------------------ 115.5, 118.10

/// CR 115.5: "A spell or ability on the stack is an illegal target for
/// itself." No counterspell of the pool is offered itself, and a cast that
/// names itself is refused; Lost in the Mist, which is asked for its targets
/// once it is being cast, is not offered itself then, and named all the same
/// the cast is taken back.
#[test]
fn a_counterspell_named_as_its_own_target_is_refused() {
    let reg = cards();
    for name in ["Counterspell", "Dissipate", "Frightful Delusion", "Lost in the Mist"] {
        let mut g = Game::new(&reg, Step::PrecombatMain, P0);
        let counter = g.hand(name, P0);
        g.lands("Island", P0, 5);
        let bolt = g.hand("Lightning Bolt", P0);
        g.put("Mountain", P0);
        g.start();
        let mine = |g: &Game| -> Vec<Action> { g.legal().actions.into_iter()
            .filter(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == counter)).collect() };
        assert!(mine(&g).is_empty(), "{name}: nothing to counter");
        g.cast(P0, bolt, &[Target::Player(P1)]);
        let [row] = mine(&g).try_into().unwrap_or_else(|rows| panic!("{name}: one spell to counter, {rows:?}"));
        // Give `wrong` where the engine asks, and leave what it asks next.
        let refused = |g: &Game, wrong: Action| {
            let (mut h, mut asked) = (g.clone(), 0);
            engine::resume_game_loop(&mut h.state, &h.reg, |_, _, _| {
                asked += 1;
                if asked == 1 { wrong.clone() } else { Action::AbandonGame }
            });
            h
        };
        if name == "Lost in the Mist" {
            g.act(P0, &row);
            let offered = |g: &Game| match g.prompt().1 {
                ResolutionChoiceKind::ChooseTargetSet { options, min: 1, max: 1, .. } => options,
                other => panic!("{other:?}"),
            };
            assert_eq!(offered(&g), [obj(bolt)], "the spell to counter");
            let h = refused(&g, Action::ResolveChoice { choice: ResolvedChoice::ChosenTargetSet(vec![obj(counter)]) });
            assert_eq!((h.zone(counter), h.state.stack.len()), (Some(Zone::Hand), 1), "{name}: at itself it is not cast");
        } else {
            let mut itself = row.clone();
            let Action::CastSpell { targets, .. } = &mut itself else { unreachable!() };
            assert_eq!(targets.as_slice(), [obj(bolt)], "{name} is offered the Bolt alone");
            *targets = vec![obj(counter)];
            assert!(!g.legal().permits(&itself), "{name} at itself is admitted");
            let h = refused(&g, itself);
            assert_eq!((h.zone(counter), h.state.stack.len()), (Some(Zone::Hand), 1), "{name}: a cast at itself does nothing");
        }
    }
}

/// CR 118.10: "Each payment of a cost applies to only one spell, ability, or
/// effect. For example, a player can't sacrifice just one creature to
/// activate the activated abilities of two permanents that each require
/// sacrificing a creature as a cost." Every ordered pair of the pool's
/// spells and abilities that sacrifice a creature of their controller's
/// choice, beside one creature and beside two: each creature paid for one is
/// gone when the next asks, and two payments are two creatures.
#[test]
fn every_creature_sacrificed_pays_for_one_cost_alone() {
    let reg = cards();
    const OUTLETS: [&str; 6] = ["Altar's Reap", "Infernal Plunge", "Disciple of Griselbrand", "Skirsdag Cultist",
        "Grimgrin, Corpse-Born", "Demonmail Hauberk"];
    let mut paid_twice = 0;
    for (first, second, fodder) in OUTLETS.iter().flat_map(|a| OUTLETS.iter().flat_map(move |b| [1, 2].map(|n| (*a, *b, n)))) {
        let mut g = Game::new(&reg, Step::PrecombatMain, P0);
        let mut sources = [first, second].map(|name| {
            if matches!(name, "Altar's Reap" | "Infernal Plunge") { g.hand(name, P0) }
            // One of a legend, its ability activated twice.
            else if name == first && first == second && g.reg.get_id_by_name(name).and_then(|c| g.reg.card_data(c))
                .is_some_and(|d| d.supertypes.contains(&Supertype::Legendary)) { ObjectId(0) }
            else { g.put(name, P0) }
        });
        if sources[0] == ObjectId(0) { sources = [g.put(first, P0); 2]; }
        let bears: Vec<ObjectId> = (0..fodder).map(|_| g.put("Grizzly Bears", P0)).collect();
        g.library("Forest", P0, 10);
        g.lands("Swamp", P0, 6);
        g.lands("Mountain", P0, 6);
        g.start();
        // Every row of `source` that pays with a creature: the creature, and the row.
        let rows = |g: &Game, source: ObjectId| -> Vec<(ObjectId, Action)> {
            g.legal().actions.iter().filter_map(|a| match a {
                Action::CastSpell { object_id, sacrifice: Some(c), .. }
                | Action::ActivateAbility { object_id, sacrifice: Some(c), .. } if *object_id == source => Some((*c, a.clone())),
                _ => None,
            }).collect()
        };
        let first_row = rows(&g, sources[0]).into_iter().find(|(c, _)| *c == bears[0])
            .unwrap_or_else(|| panic!("{first} is not offered the creature")).1;
        // The rows of the second as they stood before the first was paid for.
        let stale: Vec<Action> = rows(&g, sources[1]).into_iter().filter(|(c, _)| *c == bears[0]).map(|(_, a)| a).collect();
        g.act(P0, &first_row);
        assert_eq!(g.zone(bears[0]), Some(Zone::Graveyard), "{first}: the creature is sacrificed as the cost is paid");
        // What is a sorcery, or equips, waits for the first to resolve.
        for resolved in [false, true] {
            if resolved { g.resolve_all(); g.give_priority(P0); }
            for row in &stale { assert!(!g.legal().permits(row), "{second} takes the creature {first} was paid with"); }
            for (creature, row) in rows(&g, sources[1]) {
                assert_ne!(creature, bears[0]);
                let mut h = g.clone();
                h.act(P0, &row);
                assert_ne!(h.zone(creature), Some(Zone::Battlefield), "{second}: another creature is sacrificed");
                assert_eq!(h.zone(bears[0]), Some(Zone::Graveyard));
                if fodder == 2 && creature == bears[1] { paid_twice += 1; }
            }
            if fodder == 2 && resolved {
                assert!(rows(&g, sources[1]).iter().any(|(c, _)| *c == bears[1]), "{second} takes the second creature\n{}", g.log());
            }
        }
    }
    assert!(paid_twice >= 36, "each pair is paid with two creatures: {paid_twice}");
}

/// CR 118.10, of mana: as many of three Lightning Bolts can be cast as there
/// are Mountains, for none to three of them.
#[test]
fn every_mountain_pays_for_one_bolt_alone() {
    let reg = cards();
    for mountains in 0..=3 {
        let mut g = Game::new(&reg, Step::PrecombatMain, P0);
        let bolts: Vec<ObjectId> = (0..3).map(|_| g.hand("Lightning Bolt", P0)).collect();
        g.lands("Mountain", P0, mountains);
        g.start();
        for (n, &bolt) in bolts.iter().enumerate() {
            let offered = g.legal().actions.iter().any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == bolt));
            assert_eq!(offered, n < mountains, "{mountains} Mountains, {n} Bolts cast");
            if !offered { break; }
            g.cast(P0, bolt, &[Target::Player(P1)]);
        }
        assert_eq!(g.state.stack.len(), mountains);
    }
}

// ----------------------------------------------------- 118.12, 121.3, 121.5

/// CR 118.12 and 121.3, of Murder of Crows ("you may draw a card. If you do,
/// discard a card."): with a card to draw, whoever says yes draws it and
/// discards one card of their choice, and whoever says no does neither, for
/// one to three cards in the library and none to two in hand. With none to
/// draw, `rules_in_force_7.rs`.
#[test]
fn every_murder_of_crows_with_a_card_to_draw_draws_and_discards_one() {
    let reg = cards();
    let mut games = 0;
    for (who, says, library, held) in [P0, P1].into_iter().flat_map(|w| [true, false].into_iter().flat_map(move |y|
        (1..=3).flat_map(move |l| (0..=2).map(move |h| (w, y, l, h)))))
    {
        for pick in 0..=held {
            games += 1;
            let mut g = Game::new(&reg, Step::PrecombatMain, P0);
            g.put("Murder of Crows", who);
            let bears = g.put("Grizzly Bears", other(who));
            let bolt = g.hand("Lightning Bolt", P0);
            g.put("Mountain", P0);
            let deck = g.library("Forest", who, library);
            let mut hand: Vec<ObjectId> = (0..held).map(|_| g.hand("Walking Corpse", who)).collect();
            g.start();
            g.cast(P0, bolt, &[obj(bears)]);
            g.resolve_all();
            assert_eq!(g.prompt().0, who);
            g.answer(ResolvedChoice::YesNoDecision(says));
            if says {
                hand.push(deck[0]);
                if held > 0 {
                    assert_eq!(g.prompt().0, who);
                    let mut offered = g.options();
                    offered.sort();
                    let mut all = hand.clone();
                    all.sort();
                    assert_eq!(offered, all, "any card of the hand, the one drawn among them");
                    g.answer(ResolvedChoice::ChosenCard(hand[pick]));
                }
            }
            assert!(!g.over() && g.state.awaiting_action.is_none());
            for (n, &c) in hand.iter().enumerate() {
                assert_eq!(g.zone(c), Some(if says && n == pick { Zone::Graveyard } else { Zone::Hand }), "{}", g.log());
            }
            assert_eq!(g.state.get_player(who).library_order.len(), library - usize::from(says));
        }
    }
    assert_eq!(games, 2 * 2 * 3 * (1 + 2 + 3));
}

/// CR 121.5: "If an effect moves cards from a player's library to that
/// player's hand without using the word 'draw,' the player has not drawn
/// those cards. This makes a difference for abilities that trigger on drawing
/// cards and effects that replace card draws, as well as if the player's
/// library is empty." Every spell and ability of the pool that puts
/// a card into a hand from a library without that word, with none to five
/// cards in the library, with and without Laboratory Maniac beside it:
/// nobody loses and nobody wins. The control draws, and does both.
#[test]
fn every_card_put_into_a_hand_without_drawing_loses_and_wins_nobody_the_game() {
    let reg = cards();
    let mut games = 0;
    for (who, maniac) in [(P0, true), (P0, false), (P1, true), (P1, false)] {
        for (name, library) in ["Mulch", "Forbidden Alchemy", "Caravan Vigil", "Traveler's Amulet", "Divination"].iter()
            .flat_map(|&n| (0..=5).map(move |l| (n, l)))
        {
            games += 1;
            let mut g = Game::new(&reg, Step::PrecombatMain, who);
            if maniac { g.put("Laboratory Maniac", who); }
            let source = if name == "Traveler's Amulet" { g.put(name, who) } else { g.hand(name, who) };
            g.lands("Island", who, 3);
            g.lands("Forest", who, 1);
            g.library("Forest", who, library);
            g.library("Forest", other(who), 1);
            g.start();
            if name == "Traveler's Amulet" { g.activate(who, source, &[]); } else { g.cast(who, source, &[]); }
            g.resolve_all();
            if g.state.awaiting_action.is_some() {
                g.answer(match g.prompt().1 {
                    ResolutionChoiceKind::ChooseFromLookedAt { looked_at, .. } => ResolvedChoice::ChosenCard(looked_at[0]),
                    ResolutionChoiceKind::ChooseFromLibrary { options, .. } => ResolvedChoice::ChosenCard(options[0]),
                    ResolutionChoiceKind::ChooseTarget { options, .. } => ResolvedChoice::ChosenTarget(Some(options[0].clone())),
                    other => panic!("{other:?}"),
                });
                assert!(g.state.awaiting_action.is_none(), "{:?}", g.state.awaiting_action);
            }
            let held = g.state.objects_in_zone(Zone::Hand, who).len();
            if name == "Divination" {
                assert_eq!(held, library.min(2));
                assert_eq!((g.over(), g.winner()), match library {
                    0 | 1 => (true, Some(if maniac { who } else { other(who) })),
                    _ => (false, None),
                }, "control: Divination draws two of {library}\n{}", g.log());
            } else {
                let most = if name == "Mulch" { 4 } else { 1 };
                assert_eq!(held, library.min(most), "{name} with {library} in the library\n{}", g.log());
                assert!(!g.over(), "{name} with {library} in the library: nobody drew\n{}", g.log());
                // Nor is the draw from an empty library owed later.
                g.pass();
                assert!(!g.over());
            }
        }
    }
    assert_eq!(games, 4 * 5 * 6);
}

// --------------------------------------------------- 119.5: setting a life total

/// CR 119.5: "If an effect sets a player's life total to a specific number,
/// the player gains or loses the necessary amount of life to end up with the
/// new total." Tree of Redemption ("Exchange your life total with this
/// creature's toughness."), of either player, at every life total from 1 to
/// 40 and with none to three +1/+1 counters: the total becomes the
/// toughness, by one gain or loss of the difference, and none if they are equal.
#[test]
fn every_life_total_exchanged_is_reached_by_gaining_or_losing_the_difference() {
    let reg = cards();
    let mut games = 0;
    for (who, life, counters) in [P0, P1].into_iter().flat_map(|w| (1..=40).flat_map(move |l| (0..=3).map(move |c| (w, l, c)))) {
        games += 1;
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let tree = g.put("Tree of Redemption", who);
        if counters > 0 { g.state.add_counters(tree, CounterType::PlusOnePlusOne, counters); }
        g.state.get_player_mut(who).life = life;
        g.start();
        g.activate(who, tree, &[]);
        let lines = g.state.game_log.len();
        g.resolve_top();
        let toughness = 13 + counters as i32;
        assert_eq!([g.life(who), g.life(other(who))], [toughness, 20]);
        let changes: Vec<&str> = g.state.game_log[lines..].iter().map(|e| e.message.as_str())
            .filter(|m| m.contains(" gained ") || m.contains(" lost ")).collect();
        let want = match toughness - life {
            0 => None,
            d if d > 0 => Some(format!("p{} gained {d} life", who.0)),
            d => Some(format!("p{} lost {} life", who.0, -d)),
        };
        assert!(changes.len() == usize::from(want.is_some()) && want.is_none_or(|w| changes[0].contains(&w)),
            "life {life}, toughness {toughness}: {changes:?}");
        assert_eq!(g.state.effective_toughness(tree, &g.reg), Some(life + counters as i32), "and its toughness is the life it was");
    }
    assert_eq!(games, 2 * 40 * 4);
}

// ----------------------------------------------------------- 107.1b: below none

/// CR 107.1b: "If a calculation that would determine the result of an effect
/// yields a negative number, zero is used instead". Abattoir Ghoul ("Whenever a creature
/// dealt damage by this creature this turn dies, you gain life equal to that
/// creature's toughness.") under Heartless Summoning deals 2 to a 2/3, and
/// Morkrut Banshee's -4/-4 then kills it with toughness -1: nothing is
/// gained and nothing lost. The control kills it with a Bolt, for 3.
#[test]
fn a_ghoul_gains_nothing_from_a_toughness_below_none() {
    let reg = cards();
    for (killer, life) in [("Morkrut Banshee", 20), ("Lightning Bolt", 23)] {
        let mut g = Game::new(&reg, Step::BeginCombat, P0);
        g.put("Heartless Summoning", P0);
        let ghoul = g.put("Abattoir Ghoul", P0);
        let devils = g.put("Riot Devils", P1);
        // So that the Ghoul, a 2/1 here, lives through the combat.
        let aura = g.put("Sensory Deprivation", P0);
        g.state.get_object_mut(aura).unwrap().attached_to = Some(devils);
        let bears = g.put("Grizzly Bears", P1);
        let bolt = g.hand("Lightning Bolt", P0);
        let last = g.hand(killer, P0);
        g.lands("Mountain", P0, 2);
        g.lands("Swamp", P0, 5);
        g.start();
        g.pass();
        g.pass();
        g.act(P0, &Action::DeclareAttackers { attackers: vec![(ghoul, P1)], planeswalker_attacks: vec![] });
        g.pass();
        g.pass();
        g.act(P1, &Action::DeclareBlockers { assignments: vec![(devils, ghoul)] });
        while g.state.step != Step::PostcombatMain { g.pass(); }
        assert!([ghoul, devils].iter().all(|&c| g.zone(c) == Some(Zone::Battlefield)), "set up\n{}", g.log());
        g.cast(P0, bolt, &[obj(bears)]);
        g.resolve_all();
        g.cast(P0, last, if killer == "Lightning Bolt" { vec![obj(devils)] } else { vec![] }.as_slice());
        g.resolve_all();
        if killer == "Morkrut Banshee" {
            g.choose(devils);
            g.resolve_all();
        }
        assert_eq!(g.zone(devils), Some(Zone::Graveyard), "{}", g.log());
        assert_eq!([g.life(P0), g.life(P1)], [life, 20], "{killer}\n{}", g.log());
    }
}

// ----------------------------------- 104.2b, 104.3c, 121.2, 121.4, 121.6

/// CR 121.2: "Cards may only be drawn one at a time. If a player is
/// instructed to draw multiple cards, that player performs that many
/// individual card draws." 121.4 and 104.3c: whoever draws from a library
/// with no cards in it loses the next time a player would receive priority.
/// 104.2b and 121.6: Laboratory Maniac's controller wins instead, and only
/// its controller. Each way the pool has a player draw without choosing to,
/// from a library of none to three cards, for either player, beside a
/// Maniac of their own, of the other player's, or none. "A game ends
/// immediately when a player wins" (104.1): what the spell or ability says
/// after the draw that won, a discard or a loss of life, is not done, and
/// the spell is on the stack still.
#[test]
fn every_draw_from_too_small_a_library_loses_or_wins_beside_the_drawers_maniac() {
    let reg = cards();
    // The way, how many cards it draws, and how many of the hand and how much
    // life go after.
    let ways = [("Divination", 2, 0, 0), ("Altar's Reap", 2, 0, 0), ("Think Twice", 1, 0, 0),
        ("Desperate Ravings", 2, 1, 0), ("Civilized Scholar", 1, 1, 0), ("Bloodgift Demon", 1, 0, 1), ("the draw step", 1, 0, 0)];
    every("each of seven ways the pool has a player draw without choosing to, of one or two cards, for either player, from a library of \
           none to three cards, beside a Laboratory Maniac of their own, of the other player's, or none", |e| {
        let who = e.one(&[P0, P1]);
        let maniac = e.one(&[None, Some(who), Some(other(who))]);
        let (way, draws, discards, loses) = e.one(&ways);
        let library = e.of(4);
        let mut g = match way {
            "the draw step" => Game::new(&reg, Step::Upkeep, who),
            // Its ability is of the beginning of its controller's upkeep.
            "Bloodgift Demon" => Game::new(&reg, Step::EndStep, other(who)),
            _ => Game::new(&reg, Step::PrecombatMain, who),
        };
        if let Some(m) = maniac { g.put("Laboratory Maniac", m); }
        let deck = g.library("Forest", who, library);
        g.library("Forest", other(who), 3);
        for land in ["Island", "Swamp", "Mountain"] { g.lands(land, who, 2); }
        let source = match way {
            "the draw step" => None,
            "Civilized Scholar" | "Bloodgift Demon" => Some(g.put(way, who)),
            _ => Some(g.hand(way, who)),
        };
        let fodder = (way == "Altar's Reap").then(|| g.put("Grizzly Bears", who));
        g.start();
        match source {
            None => { while !g.over() && g.state.step == Step::Upkeep { g.pass(); } }
            Some(s) if way == "Civilized Scholar" => { g.activate(who, s, &[]); g.resolve_all(); }
            Some(_) if way == "Bloodgift Demon" => {
                while g.state.awaiting_action.is_none() { g.pass(); }
                assert_eq!((g.prompt().0, g.state.active_player, g.state.step), (who, who, Step::Upkeep));
                g.answer(ResolvedChoice::ChosenTarget(Some(Target::Player(who))));
                g.resolve_all();
            }
            Some(s) => { g.cast_sacrificing(who, s, fodder); g.resolve_all(); }
        }
        let short = library < draws;
        let won = short && maniac == Some(who);
        let said = format!("{way} for p{}, {library} in the library, Maniac {maniac:?}\n{}", who.0, g.log());
        assert_eq!((g.over(), g.winner()), match (short, maniac == Some(who)) {
            (false, _) => (false, None),
            (true, true) => (true, Some(who)),
            (true, false) => (true, Some(other(who))),
        }, "{said}");
        // The cards that were there were drawn, the top ones.
        let drawn = library.min(draws);
        assert_eq!(g.state.get_player(who).library_order, deck[drawn..], "{said}");
        let left: Vec<Zone> = deck[..drawn].iter().map(|&c| g.zone(c).unwrap()).collect();
        let gone = left.iter().filter(|&&z| z == Zone::Graveyard).count();
        assert_eq!(gone, if won { 0 } else { discards.min(drawn) }, "{said}");
        assert_eq!(left.iter().filter(|&&z| z == Zone::Hand).count(), drawn - gone, "{said}");
        assert_eq!((g.life(who), g.life(other(who))), (if won { 20 } else { 20 - loses }, 20), "{said}");
        if let Some(spell) = source.filter(|_| !matches!(way, "Civilized Scholar" | "Bloodgift Demon")) {
            assert_eq!(g.zone(spell), Some(if won { Zone::Stack } else { Zone::Graveyard }), "{said}");
        }
    });
}

/// CR 121.3: "If there are no cards in a player's library and an effect
/// offers that player the choice to draw a card, that player can choose to
/// do so." 118.12: "If you do" is of the player who chose to pay, "regardless
/// of what events actually occurred". Mentor of the Meek ("you may pay {1}.
/// If you do, draw a card.") and Murder of Crows ("you may draw a card."), for
/// either player, with none to two cards in the library, each answer, beside
/// Laboratory Maniac and not: with nothing to draw the question is asked all
/// the same; yes pays what there is to pay and loses, or wins beside the
/// Maniac; no pays nothing, taps nothing (118.3c) and draws nothing. (What
/// Murder of Crows discards is the test above's.)
#[test]
fn every_may_draw_is_open_with_no_card_to_draw_and_taken_loses_or_wins() {
    let reg = cards();
    let mut games = 0;
    for (name, who, library) in ["Mentor of the Meek", "Murder of Crows"].into_iter()
        .flat_map(|n| [P0, P1].into_iter().flat_map(move |w| (0..=2).map(move |l| (n, w, l))))
    {
        for (says, maniac) in [(true, true), (true, false), (false, true), (false, false)] {
            games += 1;
            let mut g = Game::new(&reg, Step::PrecombatMain, who);
            g.put(name, who);
            if maniac { g.put("Laboratory Maniac", who); }
            let deck = g.library("Forest", who, library);
            g.library("Forest", other(who), 2);
            let plains = g.put("Plains", who);
            if name == "Mentor of the Meek" {
                let pilgrim = g.hand("Avacyn's Pilgrim", who);
                g.put("Forest", who);
                g.start();
                g.cast(who, pilgrim, &[]);
            } else {
                let bears = g.put("Grizzly Bears", other(who));
                let bolt = g.hand("Lightning Bolt", who);
                g.put("Mountain", who);
                g.start();
                g.cast(who, bolt, &[obj(bears)]);
            }
            g.resolve_all();
            let said = format!("{name} for p{}, {library} in the library, Maniac {maniac}, {says}\n{}", who.0, g.log());
            assert!(matches!(g.prompt(), (p, ResolutionChoiceKind::YesNo { .. }) if p == who), "{said}");
            g.answer(ResolvedChoice::YesNoDecision(says));
            assert_eq!((g.over(), g.winner()), match (says && library == 0, maniac) {
                (false, _) => (false, None),
                (true, true) => (true, Some(who)),
                (true, false) => (true, Some(other(who))),
            }, "{said}\n{}", g.log());
            let drawn = usize::from(says && library > 0);
            assert_eq!(g.state.get_player(who).library_order, deck[drawn..], "{said}");
            let pays = says && name == "Mentor of the Meek";
            assert_eq!(g.state.get_object(plains).unwrap().tapped, pays, "the Plains pays exactly when they say so: {said}");
        }
    }
    assert_eq!(games, 2 * 2 * 3 * 4);
}

// -------------------------------- 105.3, 113.6b, 113.6d, 118.8d, 118.9c-d

/// Every creature card of the pool, by name.
fn creature_cards(reg: &CardRegistry) -> Vec<(String, mtg_engine::cards::CardData)> {
    let mut names: Vec<String> = reg.all_names().iter().map(|n| (*n).to_string()).collect();
    names.sort();
    names.into_iter().filter_map(|n| {
        let data = reg.get(reg.get_id_by_name(&n)?)?.card_data();
        data.card_types.contains(&CardType::Creature).then_some((n, data))
    }).collect()
}

/// CR 105.3: "If an effect gives an object a new color, the new color
/// replaces all previous colors the object had (unless the effect said the
/// object became that color 'in addition' to its other colors)." The one effect of the pool that gives a
/// color is Grimoire of the Dead's ("They're black Zombies in addition to
/// their other colors and types"): every creature card, from each player's
/// graveyard, comes back under the Grimoire's controller (110.2a), black and
/// every color it prints, a Zombie and every type it prints.
#[test]
fn every_creature_card_the_grimoire_returns_is_black_besides_its_own_colors() {
    let reg = cards();
    let creatures = creature_cards(&reg);
    let (mut games, mut stayed) = (0, 0);
    for ((name, data), owner) in creatures.iter().flat_map(|c| [P0, P1].map(|o| (c, o))) {
        games += 1;
        let mut g = Game::new(&reg, Step::PrecombatMain, P0);
        let grimoire = g.put("Grimoire of the Dead", P0);
        g.state.add_counters(grimoire, CounterType::Study, 3);
        let card = g.graveyard(name, owner);
        g.library("Forest", P0, 3);
        g.library("Forest", P1, 3);
        g.start();
        let raise = g.legal().actions.iter().find(|a| matches!(a,
            Action::ActivateAbility { object_id, ability_index: 1, .. } if *object_id == grimoire)).unwrap().clone();
        g.act(P0, &raise);
        g.resolve_top();
        if g.zone(card) != Some(Zone::Battlefield) {
            continue;
        }
        stayed += 1;
        let printed = data.cost.iter().flat_map(|c| &c.symbols).filter_map(|s| match s {
            ManaSymbol::Colored(c) => Some(*c),
            _ => None,
        });
        let mut expected: Vec<Color> = printed.chain([Color::Black]).collect();
        let mut colors = g.state.colors_of(card, &reg);
        for list in [&mut expected, &mut colors] {
            list.sort_by_key(|c| format!("{c:?}"));
            list.dedup();
        }
        assert_eq!(colors, expected, "{name}\n{}", g.log());
        let types = g.state.subtypes_of(card, &reg);
        assert!(data.subtypes.iter().chain([&"Zombie".to_string()]).all(|t| types.contains(t)), "{name}: {types:?}");
        let o = g.state.get_object(card).unwrap();
        assert_eq!((o.controller, o.owner), (P0, owner), "{name}");
    }
    assert_eq!(games, 2 * creatures.len());
    // The rest died as they came: a 0/0 with nothing to count or to copy.
    assert!(creatures.len() > 100 && stayed > 200, "{stayed} of {games} stayed");
}

/// CR 113.6b: "An ability that states which zones it functions in functions
/// only from those zones." Dearly Departed ("As long as this creature is in
/// your graveyard, each Human creature you control enters with an additional
/// +1/+1 counter on it."), the one such of the pool besides those cast from
/// there: every creature card, returned by Unburial Rites, enters with one
/// more counter for each Dearly Departed in its controller's graveyard if it
/// is a Human and none more otherwise, and with none more for one on the
/// battlefield or in the other player's graveyard.
#[test]
fn every_human_enters_with_a_counter_for_each_dearly_departed_in_its_controllers_graveyard() {
    let reg = cards();
    let creatures = creature_cards(&reg);
    let mut games = 0;
    for (name, data) in &creatures {
        let mut without = None;
        for (mine, theirs, on_the_battlefield) in [(0, 0, 0), (1, 0, 0), (2, 0, 0), (0, 1, 0), (0, 0, 1), (1, 1, 1)] {
            games += 1;
            let mut g = Game::new(&reg, Step::PrecombatMain, P0);
            for _ in 0..mine { g.graveyard("Dearly Departed", P0); }
            for _ in 0..theirs { g.graveyard("Dearly Departed", P1); }
            for _ in 0..on_the_battlefield { g.put("Dearly Departed", P0); }
            let card = g.graveyard(name, P0);
            let rites = g.hand("Unburial Rites", P0);
            g.lands("Swamp", P0, 5);
            g.library("Forest", P0, 3);
            g.library("Forest", P1, 3);
            g.start();
            g.cast(P0, rites, &[obj(card)]);
            g.pass();
            g.pass();
            let counters = g.state.get_object(card).map_or(0, |o| o.counters.get(&CounterType::PlusOnePlusOne).copied().unwrap_or(0));
            let base = *without.get_or_insert(counters);
            let human = data.subtypes.iter().any(|t| t == "Human");
            assert_eq!(counters, base + if human { mine } else { 0 },
                "{name} with {mine} in its controller's graveyard, {theirs} in the other's, {on_the_battlefield} on the battlefield\n{}", g.log());
        }
    }
    assert_eq!(games, 6 * creatures.len());
    assert!(creatures.iter().filter(|(_, d)| d.subtypes.iter().any(|t| t == "Human")).count() > 20);
}

/// CR 113.6d: "An object's ability that ... modifies what that particular
/// object costs to cast functions on the stack." Blasphemous Act ("This
/// spell costs {1} less to cast for each creature on the battlefield."):
/// with none to ten creatures, each way they may be divided between the
/// players, either player casting it, it is not offered with one land too
/// few, and is cast by tapping exactly {8}{R} less one for each creature,
/// and never less than {R} (118.7a).
#[test]
fn every_number_of_creatures_takes_that_much_off_a_blasphemous_act() {
    let reg = cards();
    let mut games = 0;
    for (who, mine, theirs) in [P0, P1].into_iter()
        .flat_map(|w| (0..=10).flat_map(move |m| (0..=10 - m).map(move |t| (w, m, t))))
    {
        let cost = 1 + 8usize.saturating_sub(mine + theirs);
        for lands in [cost - 1, cost, 9] {
            games += 1;
            let mut g = Game::new(&reg, Step::PrecombatMain, who);
            let act = g.hand("Blasphemous Act", who);
            g.lands("Grizzly Bears", who, mine);
            g.lands("Grizzly Bears", other(who), theirs);
            let mountains: Vec<ObjectId> = (0..lands).map(|_| g.put("Mountain", who)).collect();
            g.start();
            g.give_priority(who);
            let offered = g.legal().actions.iter().any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == act));
            assert_eq!(offered, lands >= cost, "{mine} and {theirs} creatures, {lands} lands");
            if !offered { continue; }
            g.cast(who, act, &[]);
            let tapped = mountains.iter().filter(|&&m| g.state.get_object(m).unwrap().tapped).count();
            assert_eq!(tapped, cost, "{mine} and {theirs} creatures, {lands} lands\n{}", g.log());
            g.resolve_all();
            assert_eq!(g.zone(act), Some(Zone::Graveyard));
        }
    }
    assert_eq!(games, 2 * 66 * 3);
}

/// CR 118.8d: "Additional costs don't change a spell's mana cost, only what
/// its controller has to pay to cast it. Spells and abilities that ask for
/// that spell's mana cost still see the original value"; 118.9c the same of
/// an alternative cost; and a reduction is of the total cost (601.2f), not
/// of the mana cost. Every card of the pool
/// milled by Mindshrieker ("+X/+X ... where X is the milled card's mana
/// value."), its owner with a Rooftop Storm, a Heartless Summoning and ten
/// creatures of theirs on the battlefield: X is the mana value printed.
#[test]
fn every_card_milled_has_the_mana_value_it_prints_whatever_it_would_cost() {
    let reg = cards();
    let mut names: Vec<String> = reg.all_names().iter().map(|n| (*n).to_string()).collect();
    names.sort();
    let mut games = 0;
    for name in &names {
        let data = reg.get(reg.get_id_by_name(name).unwrap()).unwrap().card_data();
        let printed = data.cost.map_or(0, |c| c.mana_value());
        for cheap in [false, true] {
            games += 1;
            let mut g = Game::new(&reg, Step::PrecombatMain, P0);
            let shrieker = g.put("Mindshrieker", P0);
            g.lands("Island", P0, 2);
            if cheap {
                g.put("Rooftop Storm", P1);
                g.put("Heartless Summoning", P1);
                g.lands("Walking Corpse", P1, 10);
            }
            let card = g.library(name, P1, 1)[0];
            g.library("Forest", P0, 1);
            g.start();
            g.activate(P0, shrieker, &[Target::Player(P1)]);
            g.resolve_top();
            assert_eq!(g.zone(card), Some(Zone::Graveyard), "{name}\n{}", g.log());
            assert_eq!(g.power(shrieker), 1 + i32::try_from(printed).unwrap(), "{name}, cheaper to cast: {cheap}\n{}", g.log());
        }
    }
    assert_eq!(games, 2 * names.len());
    assert!(names.len() >= 270, "{}", names.len());
}

/// CR 118.9d: "If an alternative cost is being paid to cast a spell, any
/// additional costs, cost increases, and cost reductions that affect that
/// spell are applied to that alternative cost." Every Zombie creature card of
/// the pool, cast for Rooftop Storm's {0} with no mana to be had, beside
/// Heartless Summoning's reduction and not, with none to four creature cards
/// in the graveyard: it may be cast exactly when they pay the exile it
/// prints, and that many are exiled.
#[test]
fn every_zombie_cast_for_nothing_still_exiles_the_cards_it_asks_for() {
    use mtg_engine::cards::AdditionalCost;
    let reg = cards();
    let zombies: Vec<(String, usize)> = creature_cards(&reg).into_iter()
        .filter(|(_, d)| d.subtypes.iter().any(|t| t == "Zombie"))
        .map(|(n, d)| (n, match d.additional_cost {
            None => 0,
            Some(AdditionalCost::ExileCreaturesFromGraveyard(n)) => n,
            Some(_) => panic!("a Zombie with another additional cost"),
        })).collect();
    let mut games = 0;
    for (name, asks) in &zombies {
        for (there, reduced) in (0..=4).flat_map(|t| [(t, false), (t, true)]) {
            games += 1;
            let mut g = Game::new(&reg, Step::PrecombatMain, P0);
            g.put("Rooftop Storm", P0);
            if reduced { g.put("Heartless Summoning", P0); }
            let card = g.hand(name, P0);
            let fodder: Vec<ObjectId> = (0..there).map(|_| g.graveyard("Grizzly Bears", P0)).collect();
            g.library("Forest", P0, 5);
            g.library("Forest", P1, 5);
            g.start();
            let offered = g.legal().actions.iter().any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == card));
            assert_eq!(offered, there >= *asks, "{name} with {there} creature cards");
            if !offered { continue; }
            g.cast(P0, card, &[]);
            if g.state.awaiting_action.is_some() {
                let ResolutionChoiceKind::ChooseExileFromGraveyard { options, min, max, .. } = g.prompt().1 else {
                    panic!("{:?}", g.prompt())
                };
                assert_eq!((options.len(), min, max), (there, *asks, *asks), "{name}");
                g.answer(ResolvedChoice::ChosenExileSet(options[there - asks..].to_vec()));
            }
            assert_eq!(g.zone(card), Some(Zone::Stack), "{name}\n{}", g.log());
            let exiled = fodder.iter().filter(|&&c| g.zone(c) == Some(Zone::Exile)).count();
            assert_eq!(exiled, *asks, "{name} with {there} creature cards\n{}", g.log());
        }
    }
    assert_eq!(games, 10 * zombies.len());
    assert_eq!(zombies.iter().filter(|(_, n)| *n > 0).count(), 4, "{zombies:?}");
}
