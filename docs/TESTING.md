# Where a test goes

Every file in `mtg-engine/tests/` compiles to its own binary. That is the
constraint that shapes this layout: a file per card would mean ~250 more
binaries and a slower build for everyone, so tests are grouped, and the
grouping is by **the rule under test** — with one exception, below.

The suite used to be named after the process that produced each file:
`audit_bugs.rs`, `pipeline_bugs_merged_*.rs`, `tier15_cards.rs`,
`engine_regressions.rs`, `combat_regressions.rs`. Nothing about those names
said what was inside, so the only way to find "the tests for replacement
effects" was to grep. If you are adding a file, name it after the rule or the
card, never after the run, the ticket, or the batch.

Two guards in `test_suite_guards.rs` keep this page honest:
`the_testing_guide_names_every_rule_test_file` fails the build if a rule file
is missing from the tables below or if this page names one that is gone, and
`a_cards_file_covers_exactly_the_cards_its_module_doc_lists` does the same for
each `cards_*.rs` file's own card index.

## Deciding

**Is your test about a rule the engine implements generally?**
Put it in the file for that rule. If none fits, make one, named for the rule.

| area | file |
|---|---|
| replacement effects (CR 614) | `replacement_effects.rs`, `enters_tapped_replacement.rs` |
| triggered abilities (CR 603) | `trigger_dispatch.rs`, `trigger_snapshots.rs`, `trigger_priority.rs`, `intervening_if.rs`, `enter_trigger_conditions.rs`, `empty_triggers.rs`, `phantom_triggers.rs`, `simultaneous_events.rs` |
| a trigger outliving its source (CR 113.7a) | `trigger_source_independence.rs`, `trigger_independence.rs`, `ltb_controller.rs` |
| an ability's source gone and back, a new object it does not act on (CR 400.7) | `ability_source_new_object.rs` |
| trigger targets (CR 603.3d, 608.2b) | `trigger_targets_declared.rs`, `trigger_target_recheck.rs` |
| whose upkeep / whose permanent a trigger watches (CR 603.2) | `your_upkeep_scope.rs`, `curse_and_equip_scope.rs` |
| continuous effects (CR 611) | `continuous_effects.rs`, `snapshot_anthems.rs`, `attacking_creatures_anthem.rs`, `equipment_human_conditional.rs` |
| costs (CR 601.2b/f) | `spell_costs.rs`, `tap_cost_legality.rs`, `counter_costs.rs`, `tap_creatures_cost.rs`, `xcost_mana.rs`, `x_cost_spells.rs`, `x_cost_funding_flow.rs`, `funding_build_options.rs` |
| mana | `lands_and_mana.rs`, `mana_filters.rs`, `mana_ability_offers.rs`, `equipment_autotap.rs`, `autotap_brute_force.rs` (the planner against a hand-tap oracle over seeded boards, and over every board of up to two sources), `autotap_beyond_the_hand.rs` (what a plan keeps payable besides the hand: abilities, flashback, payments during resolution) |
| casting and resolution (CR 601, 608) | `spells.rs`, `spell_cleanup.rs`, `multi_target_and_mill.rs`, `instant_interaction.rs` |
| flashback (CR 702.34) | `flashback.rs`, `flashback_multiple_instances.rs` |
| targeting and legality | `characteristics_targeting.rs`, `ability_target_protection.rs`, `hexproof_filter.rs`, `player_protection.rs`, `resolution_time_checks.rs`, `submitted_targets.rs`, `cast_target_specs.rs`, `targeting_vocabulary.rs`, `prompt_shapes.rs` |
| registry lookup and `CardBehavior` hook defaults | `registry_and_behavior_contracts.rs` |
| the fuzzing oracle checks itself | `invariant_checker.rs`, `invariant_families.rs`, `invariant_event_window.rs`, `invariant_legal_offers.rs`, `invariant_prompt_shapes.rs`, `invariant_object_shapes.rs` |
| CR 400.7 zone-change memory and copy identity | `zone_change_memory.rs` |
| the legend rule (CR 704.5j) | `legend_rule.rs` |
| a save is a reproducible artifact (byte-identical for one state) | `save_reproducibility.rs` |
| hidden information: a player's view is the same whatever they cannot see (CR 401.2, 402.3), and the log both seats are sent names no card no one has seen (400.2) | `view_hidden_information.rs`, `invariant_shared_log.rs` |
| a save is resumed, not replayed: the game continues as the uninterrupted one would, and turn 1 starts once | `resume_game_loop.rs` |
| destruction only reaches permanents (CR 701.8a) | `destroy_targets_permanents.rs` |
| an ability's controller and requirement are fixed at activation (CR 602.2a, 601.2c) | `activation_controller.rs` |
| fizzling | `fizzle.rs` |
| activated abilities (CR 602) | `activated_abilities.rs`, `activated_no_stack.rs` |
| an ability granted twice is two abilities and one offer (CR 113.2c) | `granted_ability_offers.rs` |
| regeneration (CR 701.19) | `regeneration.rs` |
| summoning sickness (CR 302.6) | `summoning_sickness.rs` |
| planeswalkers, loyalty (CR 306, 606, 704.5i) | `planeswalkers.rs` |
| combat | `combat.rs`, `combat_rules.rs` |
| what is worth stopping a player for (CR 117.3d, 605.1a) | `auto_pass_gate.rs` |
| an answer the prompt never offered is not played (CR 508.1, 104.3a) | `unoffered_answers.rs` |
| a set of cards is checked against the prompt that asked for it (CR 514.1, 103.5) | `set_prompt_contents.rs` |
| combat damage division among blockers (CR 510.1c, 702.19b) | `combat_damage_division.rs` |
| attacking planeswalkers (CR 508.1b, 702.19b, 702.19f) | `planeswalker_combat.rs` |
| damage | `damage_pipeline.rs`, `damage_helper.rs` (any target includes planeswalkers), `inline_damage.rs` |
| choosing among replacement and prevention effects on one damage event (CR 616.1) | `damage_effect_choice.rs` |
| state-based actions (CR 704) | `state_based_actions.rs`, `attachment_legality_sba.rs` |
| tokens and counters | `tokens_counters_triggers.rs`, `token_is_not_a_card.rs`, `token_copy.rs` |
| the rules in force, where a reading of all of them found the engine did otherwise | `rules_in_force_1.rs`, `rules_in_force_2.rs`, `rules_in_force_3.rs`, `rules_in_force_5.rs` |
| ranges of rules the engine once departed from: conceding at any time, may and "if you do", the cleanup step's priority, the order of one ability's triggers, a delayed ability of several tokens, illegal actions reversed (CR 104.3a, 118.12, 121.3, 514.3a, 603.3b, 603.7b-c, 734.1-2) | `rules_in_force_7.rs` |
| the rules of a card's parts, the zones and the turn that no other test plays (CR 200-514) | `rules_in_force_4.rs` |
| the official rulings that stand on more than one card (flashback's, the double-faced cards', a creature exiled or sacrificed to cast a spell, a token's name), each for every card it is of | `rulings_shared.rs` |
| ranges for the rules of a card's parts, the zones and the turn whose proofs did not range over what the rule does (CR 200-514) | `rules_in_force_12.rs` |
| games of rules on keywords, copies, double-faced cards and loops that nothing else plays | `rules_in_force_6.rs` |
| ranges of what the proofs of the state-based actions, of damage and of a search take for granted of the engine's other functions (`scripts/kani/standins.tsv`): actions that meet in one check or follow one another, legends however they come about, protection beside another prevention, attachments on what they may not be on, a land put onto the battlefield tapped, what is lethal to a worn blocker (CR 104, 510, 603.8, 616, 704) | `rules_in_force_18.rs` |
| the rules of sections 100-122 whose proofs, read by a second reader, did not play what the rule ranges over: every sequence of moves beside the timing rules (CR 117), who an ability on the stack belongs to once its source is taken or gone (109.5), every card of the pool off the battlefield (113.6), numbers below none and undefined (107), and more | `rules_in_force_11.rs` |
| ranges of rules of parts 601 to 616 whose proofs a second reader found too narrow: control and its durations, when things may be cast and activated, costs, delayed abilities, what is prevented or replaced | `rules_in_force_13.rs` |
| ranges of the rules of sections 101-117 that only proofs of one engine function stood beside: mulligans, whose turn it is, what may be done at each moment of it, what each symbol of a cost is paid with, what may be a target; and what an object is in each zone and whose, who an opponent is, and how a game is lost, won or drawn | `rules_in_force_14.rs`, `rules_in_force_14_2.rs` |
| what a source, a sacrifice, an enchanted creature or an exiled card is once something has died and come back, or two abilities resolve after their source is gone (CR 400.7, 607.2a); what a copy of a copy of a token is (707.3) | `engine_review_1.rs` |
| games of what a second reading of the engine found it did otherwise than the rules | `engine_review_2.rs` |
| every combination of a range, counted: the enumerator range tests play by (`every.rs`, in `common`) | `every_combination.rs` |
| the official rulings of the cards from Gutter Grime to the end of the ledger (`scripts/kani/rulings.tsv`), each played over the range it speaks of | `rulings_second_half.rs` |
| the official rulings of the cards from Abattoir Ghoul to Grizzled Outcasts that stand on one card, each over the range it speaks of (`scripts/kani/rulings.tsv` names the tests beside the rulings) | `rulings_first_half.rs` |
| ranges of the rules of objects and abilities: cards and tokens, what an ability refers to, activation restrictions, zone-change triggers, conceding (CR 108-604) | `rules_in_force_9.rs` |
| every combination of a stated range of the rules of activating, revealing, searching and shuffling, of haste, lifelink and protection, of double-faced cards, of loops and of actions undone | `rules_in_force_8.rs` |
| copies and linked abilities: each creature copied in each way the cards have, and a copy beside the card it copies through every ability | `rules_in_force_10.rs` |
| ranges of the rules of priority, costs and zones: who is asked in a turn, what may be done when, what is dealt with before priority, and each cost of the pool (CR 117, 118, 402.2, 403.3); played on the table of `common` (`table.rs`) | `rules_in_force_15.rs` |
| ranges of the rules of damage, life, counters, legends, control, size and of a permanent that comes back (CR 119-122, 205, 208, 301-306, 400.7) | `rules_in_force_15_2.rs` |
| ranges of the mana of abilities and of an {X}, of a permanent that comes back beside one with no past, in combat too, of whose graveyard a creature goes to, and of creatures that die together (CR 117.5, 118.3, 400.7, 404.1) | `rules_in_force_15_3.rs` |
| ranges of where every card is after any two ways of moving one, and of a stack a spell is countered out of (CR 121.1, 400-405) | `rules_in_force_15_4.rs` |
| ranges of a combat: its steps, who is in it and until when, what triggers on attackers and blockers and when that is done, and every assignment of its damage (CR 506-511) | `rules_in_force_16.rs` |
| ranges of what is put on the stack, for every spell and activated ability of the pool: what it is there and whose, what is refused, and what never goes there (CR 405.4, 601.2, 602.2, 605.2) | `rules_in_force_16_2.rs` |
| ranges of what lasts until end of turn, of what triggers on leaving, on a state and on entering, of a target illegal as its spell or ability resolves, and of who is asked what a permanent enters as (CR 514.2, 603, 608.2, 614.12a) | `rules_in_force_16_3.rs` |
| ranges of what a resolving spell or ability does and of the effects it leaves behind: what an ability speaks of whatever has become of it meanwhile (`meanwhile.rs`, in `common`), when a spell or an ability leaves the stack, each Aura, what every static ability gives or changes at each moment, each order of the effects on combat damage, every card that watches creatures die (CR 603.10, 608.2k-616.1f) | `rules_in_force_17.rs` |
| ranges of keyword actions and abilities: every way to die and what a regeneration shield answers for, equipping, fighting, playing a land, shuffling, transforming, trample with deathtouch, flash, protection from the source of an ability (CR 614.3-614.17c, 701.3b-702.19d) | `rules_in_force_17_2.rs` |
| ranges of the turn-based and the state-based actions: what each step begins with, Garruk's state trigger, deaths that follow from deaths, what is so only on the way through a resolution, losing at 0 life, the legend rule (CR 703.1-704.5j) | `rules_in_force_17_3.rs` |
| ranges of what those three leave out: the creature an attack or its damage names, a sacrificed creature and a milled card; a source that turns over under Spare from Evil; the tokens of a Geist under Parallel Lives; what enters tapped however it comes, under one Essence of the Wild or two, and beside what arrives or leaves with it; a shield whatever becomes of its creature; the indestructible and the deathtouch of each card; a legend with a shield; an Evil Twin's own ability; each state-based action in each step and turn; the pools between two damage steps and the turn's effects as the discard is made; a Mirror-Mad Phantasm that comes back in one resolution (CR 608.2k, 609.7b, 610.2, 611.2b, 611.3a, 614.1d, 614.3, 614.4, 616.1, 701.8b, 702.12b, 702.16b, 703.4n, 703.4q, 704.2-704.5n) | `rules_in_force_17_4.rs` |
| ranges of what may be a target, as it is chosen by a submitted action and as what is aimed at it resolves, for every spell and ability of the pool that has one (CR 109.2, 115, 601.2c, 608.2b), and of what an Evil Twin may enter as a copy of, which is no target (614.12a) | `rules_in_force_19.rs` |
| ranges of what the proofs of the engine's functions take for granted of prevention, payments and enchant abilities: all damage to an Unbreathing Horde, every payment made as something resolves, Auras that ask a quality of a creature (`scripts/kani/standins.tsv`); and of blocks of a creature with menace, had once or more often (CR 702.111) | `rules_in_force_19_2.rs` |
| copying (CR 706) | `copy_effects.rs` (what is copied), `token_copy.rs` (what `create_token_*` must carry across) |
| entering as a copy (CR 707.5) | `enters_as_copy.rs` |
| transform / DFCs (CR 712) | `transform_dfc.rs`, `dfc_zone_cleanup.rs`, `transformed_display.rs`, `werewolf_cards.rs`, `werewolf_subtype_after_transform.rs` |
| graveyard order (CR 404.2) | `graveyard_order.rs` |
| zones and object identity (CR 400.7) | `zones_and_state.rs`, `zone_change_resets_object.rs`, `until_eot_object_identity.rs`, `token_is_not_a_card.rs` |
| control and duration | `control_change.rs`, `control_durations.rs`, `enters_under_control.rs` |
| turn structure and priority | `turn_structure.rs`, `priority.rs`, `apnap.rs`, `no_empty_decisions.rs` |
| starting the game (CR 103) | `mulligan.rs`, `match_play_draw.rs` |
| ending the game (CR 104: a concede or forfeit ends it at once) | `concede_ends_the_game_at_once.rs` |
| choices the engine must not make for a player | `auto_pick.rs`, `sacrifice_choice.rs` |
| what the player is shown | `harness_display.rs`, `protection_wording.rs` |
| what the game log has to explain | `log_attribution.rs` |
| characteristics (the `state.rs` layer) | `characteristics_invariant.rs`, `characteristics_card_sweep.rs`, `card_data_invariants.rs`, `subtype.rs`, `keywords.rs`, `enchantments.rs` |
| fuzzing reach (every card in a coverage deck) | `deck_coverage.rs` |

**Is it "does this card do what its oracle text says"?**
That is the exception. Those go in a `cards_*.rs` file, grouped by what the
cards have in common, because the useful index for an acceptance test is the
card name and `grep` already provides it. Each file's module doc lists the
cards it covers — that list is checked against the file, so browsing works
too.

| what the cards have in common | file |
|---|---|
| several interacting abilities at once | `cards_complex_creatures.rs` |
| turning into something else | `cards_transforming_permanents.rs` |
| vanilla and keyword creatures, combat instants, auras | `cards_vanilla_and_keywords.rs` |
| combat damage triggers | `cards_combat_damage_triggers.rs` |
| death triggers and token makers | `cards_death_triggers_and_tokens.rs` |
| morbid, and leaves-the-battlefield | `cards_morbid_and_ltb.rs` |
| upkeep triggers and Curses | `cards_upkeep_triggers_and_curses.rs` |
| removal and bounce | `cards_removal_and_bounce.rs` |
| graveyard interaction | `cards_graveyard_interaction.rs` |
| lands and other mana sources | `cards_lands_and_mana_sources.rs` |
| equipment | `cards_equipment_and_artifacts.rs`, `cards_equipment_costs.rs` |
| sacrifice and other additional costs | `cards_sacrifice_and_additional_costs.rs` |
| activated abilities on permanents | `cards_activated_abilities.rs` |
| every card whose Oracle text a small grammar can read (spells and their flashback, creatures and their triggers on deaths, casts and creatures entering, statics, Auras and Equipment and what they grant, lands, mana and activated abilities, both faces of double-faced cards, upkeeps and end steps, combat and every creature's declarations), at every target and every answer, against a reference reading of the rules (no hand-written cases; tier 3 of `docs/plans/formal-verification.md`; `CARD_SEMANTICS_EVERY_FIGHT=1` widens the equipped fights), on fixed boards and on boards generated from seeds (`CARD_SEMANTICS_BOARDS`, default 4, from `CARD_SEMANTICS_FIRST_BOARD`; `docs/plans/cards-in-the-loop.md`) | `card_semantics.rs` |
| every card's printed characteristics (name, cost, types, power and toughness, colour indicator, rules text, keywords, flashback cost) against its Oracle record, field by field, for every card | `card_characteristics.rs` |
| spells and enchantments | `cards_spells_and_enchantments.rs` |
| evasion, and P/T that depends on the board | `cards_evasion_and_graveyard_pt.rs` |
| cards that change what the rules allow | `cards_rule_modifiers.rs` |
| where the implementation takes a shortcut | `cards_shortcuts_taken.rs` |

A card with enough tests to be worth its own binary gets its own file, named
after the card:

| card | file |
|---|---|
| Geist of Saint Traft, and the delayed end-of-combat exile (CR 603.7) | `geist_of_saint_traft.rs` |
| Olivia Voldaren | `olivia_voldaren.rs` |
| Moonmist | `moonmist.rs` |
| Graveyard Shovel | `graveyard_shovel.rs` |

"Enough" has meant five or more in practice — thirteen
files with three or four tests apiece were folded back into the `cards_*.rs`
group, because a binary per three assertions costs everyone build time and
tells a reader nothing the module doc's card list would not.

**Is it a guard rather than a behaviour test?**
Some tests read the source tree and fail if an invariant is broken — one
replacement mechanism, one trigger construction site, one continuous-effect
walk, one cost determination, one owner for spell cleanup. They live beside
the behaviour tests for the same rule, except the ones about the test suite
itself, which live in `test_suite_guards.rs`. Add one when a refactor
establishes an invariant that nothing else would notice being violated:

- `characteristics_invariant.rs` — card code reads characteristics through the accessors
- `engine_knows_no_cards.rs` — no card names in the engine
- `proofs_build.rs` — no type of the engine has a destructor of its own, which is what lets the Kani build leave undropped what every other build drops (`scripts/kani/differences.tsv`)
- `replacement_effects.rs::replacement_has_exactly_one_mechanism`
- `trigger_source_independence.rs::triggers_are_built_in_one_place`
- `continuous_effects.rs::continuous_effects_are_read_in_one_place`
- `spell_costs.rs::spell_costs_are_determined_in_one_place`
- `test_suite_guards.rs` — the guards on the suite itself: no test may claim
  it is failing, call a hook the card leaves at its default, assert a card's
  own data back at itself, end the turn by hand, assemble a `CombatState` by
  hand, or name a source file that does not exist; no card may move a spell
  off the stack itself; only the damage pipeline marks damage or removes
  loyalty for it; and this page must name every rule file.

## Helpers

`tests/common/mod.rs` holds the shared setup: `registry()`, `game_at_step`,
`named_permanent`, `spell_in_hand`, `declare_combat` / `attacks_unblocked` /
`attacks_blocked_by`, `attach_curse_to_player`, `counters_of`, and the rest.
Every test file does `mod common; use common::*;`.

Do not write a local copy of a helper that already exists there — `registry()`
alone had been written out 89 times. If your setup is genuinely different
(`player_protection.rs` builds a registry with an extra card registered), that
is a different helper, not a copy, and it can stay local.

## Running

    ANTHROPIC_API_KEY=dummy cargo test --workspace

The key can be anything; without it the six `llm_conversation` tests in
`mtg-player` fail at construction.

Check the exit code, not a grep of the output — a test binary that fails to
compile reports zero failures because its tests never ran. See the "Verifying
test results" section of `CLAUDE.md`.

## Proofs

A test checks the inputs someone wrote down. Some properties are also
proved, for every input: the rules arithmetic in the `mtg-kernel` crate with
Verus, and the engine-side glue around it in `mtg-engine/src/proofs/` with
the Kani model checker. `scripts/prove.sh` and the `proofs` workflow run
both; they are not part of `cargo test`. `scripts/prove.sh exhaustive` runs
the bounded exhaustive checks at a larger scope than `cargo test` affords,
and `scripts/fuzz-engine.sh` fuzzes the whole engine with libFuzzer. What each proof covers, and what it
does not, is in `docs/plans/formal-verification.md`. A defect a proof finds
gets an ordinary test here as well, so the suite guards it on a machine
without the provers.
