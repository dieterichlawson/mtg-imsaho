# Verification goals (set 2026-11-27)

What the card proofs were, as measured on 2026-11-27, and why that was
not enough:

- 604 Kani harnesses run a card's own code over the real engine. None
  of them goes through the engine's cast or its stack: each calls the
  card's hook directly.
- About 279 of them fix every value, so each is one scenario, and about
  325 leave a little open, usually which player or a yes/no (counted by
  matching `kani::any` in each harness and the helpers it calls, so the
  split is approximate).
- The engine's own proofs stand in for 165 distinct engine functions
  where one function calls another (`has_keyword`, `move_object`,
  `is_creature`, the target checks, the payment's reserve and the rest).
  Whether a stand-in says what the function does is argued in prose, not
  checked.
- 12 engine proofs do not finish.
- Nothing measures whether the card proofs would notice a wrong card.

"A card works" means: cast in a game, it does what its text says and
nothing else, whoever casts it, at whatever it may target, and the
engine refuses what the rules refuse. The goals below are that, each
with a number a script can count. `reports/verification-scoreboard.md`
(goal 0) is where they are counted; a goal is done when its number says
so, not when a commit message does.

## The goal in force (set 2026-12-23)

Asked whether the engine can be called completely proved correct, the
answer was no, and that finishing the goals below would not have made it
yes: they end in single games, and a proof of one game is a proof of
that game. So the target is raised, and the goals and layers below are
read under this one. It is done when `reports/verification-scoreboard.md`,
written by `scripts/verification-scoreboard.py` on the committed code,
shows all of:

1. **The rules in force.** The edition of the Comprehensive Rules the
   engine is held to is named and is the latest published, and the Oracle
   texts and rulings are Scryfall's of the same day. Every rule of that
   edition that can matter to a two-player game with these cards is on a
   ledger with the proof that plays it, and none is known to be broken.
   Every one of the pool's 448 rulings is accounted for.
2. **Single games.** Every one of the 998 printed lines is claimed by a
   row played through the engine's own loop, and every row passes on the
   shipped build, recorded with the fingerprint of the sources it ran on.
3. **Ranges.** Every card and every rule on the ledger has a proof over
   a range and not one game: every combination of who casts it, from
   where and when, each kind of legal and illegal target, each amount its
   text reads from none to a written bound, life totals, damage and
   counters, the size of a hand and a library, and the other player's
   answer to it, as far as each applies to it. It is a proof if it leaves
   the values open to the prover (Kani, or Verus without a bound), or if
   it plays every combination on the shipped build and prints how many.
   A sample is not one. Each states its range.
4. **Cards together.** Every pair of the pool's cards played on small
   boards, every order and every choice, against the reader of card text
   (`card_semantics`); all 199 permanents can be pieces.
5. **Realism.** No harness calls a card's hook; no engine function is
   stood in for unchecked; every `cfg(kani)` difference from the shipped
   engine is gone or proved to change nothing.
6. **Teeth.** Every card's code and the engine's rules are changed one
   way at a time by a script, not by hand-picked mutants, and every
   change fails a proof or is listed with the reason no game can see it.
7. **The claim.** `reports/verification-claim.md` says in plain words
   what is proved, within which limits, what it rests on (the compiler,
   the provers, the reader of card text), and what is not proved, item by
   item. It is the most that may be said of the engine: "proved correct
   within these limits", never "completely".

Decided with it, by the goals' owner:

- **A row's test on the shipped build is its recorded run.** A row leaves
  nothing to a solver, so Kani would follow the one game the test plays.
  Kani is kept for the proofs that leave something open.
- **What AWS may spend goes to those.** The month's limit is still $100,
  and passing it still has to be asked first. The 1,099 engine proofs
  recorded SUCCESSFUL took 62.6 hours of solver when they last ran: about
  $8 on the machine priced below, ten at once.

What the scoreboard does not count yet, and has to before this can be
done: 1 (beyond the rulings), the rows' recorded tests of 2, and 3, 4, 6
and 7. In order: the deviations from the rules in force that the audit of
2026-12-23 finds; the lines without a row; the scoreboard's new counts;
then ranges, a rule before the cards that lean on it; pairs beside them,
which only need machines; then teeth, realism and the claim.

## Why the stack was out of reach, and that it no longer is

One measurement on 2026-11-18 had `resolve_top_of_stack` under a real
card out of memory at 12 GB, and the plan recorded the stack as out of
reach "whatever is open". No cause was found then. Found on 2026-11-27,
a step at a time on Divination with nothing open:

| What runs | Result |
|---|---|
| the card's hook alone | proves, 75 s |
| the hook, and the spell moved where a resolved spell goes | proves, 81 s |
| `resolve_spell_as`: the engine's resolution of a spell, short of reading it off the stack | proves, 83 s |
| `resolve_top_of_stack` | out of memory at 6 GB |
| the stack's steps written out in the harness, its other kinds of entry answered with a panic | still in symbolic execution at 400 s |

So the cost was neither the card nor the resolution, and not the other
kinds of stack entry: it was the spell's id as read back off the stack.
`scripts/precise-enums.py`, which rewrites the program so that CBMC
knows the value of an enum built from known parts, left one case alone
on purpose: a narrow variant of a union wider than 1,024 bits. A stack
entry is 1,664 bits and `StackEntry::Spell(id)` is 64 of them. The
entry was therefore unknown to symbolic execution, the id read off it
was any object's, and everything the resolution did with it was done to
every object. The limit is there for narrow variants that hold a
pointer; a variant with no pointer in it is plain bits. With the rule
extended to those (`--wide-pointer-free`), `resolve_top_of_stack` on the
same board proves in 83 s.

### What each step of the game loop costs

One pass of the game loop (`engine::run_game_loop_inner`) is: what is
checked before a player receives priority (`before_priority`: the
state-based actions and the triggers collected, CR 117.5); the actions
the engine offers (`legal_actions`); the action, by `submit_action`; and
priority handed on (`hand_on_priority`), which resolves the top of the
stack when every player has passed. Measured on this container (4 cores,
15 GB), 2026-11-27, with the driver reading CBMC's plain output; steps
are CBMC's of symbolic execution (one proof of 791 thousand steps
peaked at 3.6 GB).

Divination, its caster's library two cards, nothing on the battlefield:

| What runs | Result |
|---|---|
| the cast, each player's pass and the resolution, by `submit_action_on` and `hand_on_priority` | proves, 95 s, 812 thousand steps |
| `legal_actions` alone | out of memory at 11 GB: 2.39 million steps, then the formula |
| `submit_action`, with its copy of the game | out of memory at 6 GB |
| the same spell from a library of one, which ends the game | over 6 GB: the engine keeps a copy of the final state (`end_game`) |

Doom Blade at the other player's 2/2, a second 2/2 beside it:

| What runs | Result |
|---|---|
| the board alone | 39 s, 287 thousand steps |
| the cast alone (targets checked, cost paid, on the stack) | proves, 88 s, 731 thousand steps |
| the cast, each pass and the resolution (target checked again, destroyed) | proves, 138 s, 1.03 million steps |
| what is checked before priority, alone, on the board as built | proves, 57 s, 500 thousand steps |

So the engine's cast, its stack and its resolution are in reach for a
real card at a real target. The check before priority cannot be left
out and still be the game: `submit_action` clears the event list as
each action begins, so an event not collected before the next action is
a trigger that never happens. Every pass of the loop whole, then:

| What runs | Result |
|---|---|
| Divination, its caster's library three cards and the other player's one: every pass whole | proves: 616 s over three rounds of learning loop bounds, the last 196 s and 1.62 million steps |
| Doom Blade at the 2/2: every pass whole | not finished at 1,500 s, still in symbolic execution |

Two things were learned getting there. First, a proof's own board
decides whether the events are readable at all. With room reserved in
the event list for 40 events, an event read back from it is of a kind
symbolic execution does not know: read off what CBMC was unwinding,
Doom Blade's proof was dropping the list as every kind of event and
collecting triggers through the collectors for a milled creature card,
a death, combat damage and blockers, none of which had happened, and it
ran out of memory at 11 GB (with room for 96 too). With room for 32 the
kind is known, and it is in no such collector. (Probed with one event
in an empty list: known with room for 8, 10, 16, 21, 22 and 32; not
with 40, 42 or 43. Divination ran out of memory at 11 GB with room for
48 and proves with room for 32.) Second, what symbolic execution knew of an event stopped at its kind.
Probed with one event in the list: it knew the object of `Tapped`,
`CardDrawn` and `ManaPoolEmptied`, and not the object of `ObjectMoved`
or `LeftBattlefield`, pushed by a proof or by the engine's
`move_object`. A Kani build lays an enum out as declared, and CBMC
keeps an event as its widest variant, `CreatureDied`; the two that were
lost end in single bytes (a zone, a controller) after their object, and
those bytes fell on the pointer of `CreatureDied`'s `name`. So after a
permanent left the battlefield the trigger collectors looked up any
object for the one that left and any card for its card, and went on to
describe a trigger for it: when stopped, the proof was in the string
search of that description. `CreatureDied` now has, in a Kani build
only, its plain fields before its string and lists, and the damage
events their amount first, so that no narrower event reaches a pointer
of it. With that:

| What runs, a creature beside the permanent | Before | After |
|---|---|---|
| a creature returned to its owner's hand by `move_object`, then what is checked before priority | not finished at 360 s | proves, 92 s |
| an artifact destroyed by `try_destroy`, then the same | not measured | proves, 101 s |
| a creature destroyed by `try_destroy`, then the same | not finished at 360 s | not finished at 420 s |

The last row was a fault of `scripts/precise-enums.py`, found later the
same day, and not of the event. (The guess written here first, that one
of the event's parts was not a value CBMC knew, was wrong: a death built
of constants was as unknown as the engine's own.) The script puts each
enum's widest variant first in its union, because symbolic execution
keeps a symbol for every field of every member and fills each by
reading the union's bytes through the first member with a field of that
type there. It recognised an enum's union by its variants' names, and
looked for the naming of a niche-encoded enum only: for a tagged enum,
which `GameEvent` and the engine's other large enums are in a Kani
build, it reordered nothing (0 unions in the program looked at, 11 once
fixed). So `GameEvent`'s first member stayed `TurnStarted`, a death's
`object` was read as `CardDrawn`'s `object` and its `card_id` out of
`EnteredBattlefield`'s bytes, and since the value kept holds pointers
(the dead creature's name and subtypes) neither read could be
simplified. Read off CBMC's own program for a probe (`--program-only`):
`cases..CreatureDied..object..0 == { .CreatureDied={ ... } }.CardDrawn.object.0`.

With the widest variant first:

| What runs | Before | After |
|---|---|---|
| a death built of constants, pushed on the event list and read back | of no known creature | known |
| the engine's own death event, the same | of no known creature | known |
| Doom Blade destroying a creature, every pass whole | still in symbolic execution at 1,500 s | proves, 757 s over two rounds, the second 322 s |
| Doom Blade at an indestructible creature, every pass whole | not done at 1,200 s | proves, 342 s |
| the 28 proofs of the paragraph below, their solvers' seconds in all | 1,358 | 1,116, all 28 proved, none slower |

The fix changes the program every harness is run as, so every result
recorded before it is to be had again with it.

28 existing proofs that build or collect these events were run again
with the new order and all prove: 7 of `proofs::actions::damage`, 6 of
`destruction`, 5 of `trigger_resolving`, 1 each of `triggering` and
`moving`, and 8 of the card proofs. (The commit that made the change
says nine card proofs; it was eight.) The other harnesses have not been
run again with it.

So on this machine, with that fix: a spell goes through every pass of
the loop whether a creature dies of it or not, and so does a cast the
engine refuses.

Two more limits of this machine: Kani's own compiler is stopped for
memory building four of these proofs at once (two at a time build), and
each proof is then 80 to 110 MB of program that CBMC's tools each read
and write before CBMC starts.

### What a run of them takes, and where it is to run

The first batch on this container (4 cores, 15 GB), one proof at a time,
gave 10 results in 107 minutes, of which 58 were the solver's and the
rest the builds and the tools before it: Bramblecrush destroying an
artifact of each player's, an enchantment and a land (315 to 359 s
each), Doom Blade at a creature with a regeneration shield (439 s) and
refused at a black creature of each player's and at an artifact (62 to
71 s) prove; Doom Blade at an indestructible creature was still in
symbolic execution at 1,200 s, and why is not found. At that rate the
267 proofs written and not yet run are two days of this container, and
a background job here is stopped at two hours.

So the run is made one that can go elsewhere, in
`.github/workflows/proofs-full.yml`, dispatched by hand:

- `harnesses: new` runs only the proofs with no result yet
  (`scripts/prove.sh kani-new`), and is red only if one is left with
  none: a new proof that does not finish is what it is to find out.
- `machine: github` (the default) shares them over 30 of GitHub's
  runners, which are this container's size: the volume, not the memory.
- `machine: aws` rents one machine for the run, proves every share on
  it at once (`scripts/prove.sh kani-shares`) and terminates it
  (`scripts/ec2-run.sh`): 32 cores and 256 GB unless told otherwise,
  and a solver may be given more than 12 GB there.

`machine: aws` was first dispatched on 2026-11-27, and its first runs
were of the script more than of the proofs. A fresh machine is 32 cores
and 246 GB, and has Rust and Kani on it 43 seconds after it answers.
What the runs showed, each fixed since (`scripts/ec2-run.sh` says how):
the account had no default network; the Spot market had none of one
type in one region minutes after it had; a run cancelled left its
machine running, found by listing the machines a minute later
(`scripts/ec2-sweep.sh`, `harnesses: sweep`); the script was not
watching a run while it ran; and a Spot machine was reclaimed four
minutes in. `harnesses: named` runs chosen harnesses with most of the
machine's memory, to find out what a proof takes.

A proof's result now also says which of its own assertions no execution
reached. A proof here is one case of a family that asserts under each
case's branch, so some are expected: Bramblecrush destroying a land
reaches the assertions of a permanent destroyed and not those of one
left as it was or of a shield used, and Doom Blade at a regenerating
creature the reverse. An unreached assertion that is the case's own
would be a proof of nothing, and is now visible as one.

A sizing run on 2026-12-08 (run 48031035481, at cb50f459) put 56 rows
through the stack on one rented machine (Spot r7a.8xlarge, 32 cores and
246 GB), ten at once, a solver given 22 GB and 3,000 s a run. The
script stopped it at 320 minutes with its results kept and gave the
machine back; a sweep after it found none left. 53 of the 56 had a
result: 31 SUCCESSFUL (389 s to 8,542 s, the median 1,451 s), 9 over
the 22 GB, 9 out of time, and 4 FAILED. The 4 are rows of Auras
entering attached (Dead Weight, Holy Strength, Spectral Flight, Bonds
of Faith), failed on the comparison of the whole game at a commit
before the engine stopped clearing an Aura's mark of having come this
turn (below): Kani and the tests found the same thing, and as tests the
four pass on the code as it stands.

The 53 took 36.9 hours of solver between them, 0.70 of an hour a row
whatever came of it. At that rate the 2,125 rows there are on
2026-12-08 are about 1,480 hours of one share: 148 hours of that
machine with ten at once, about $185 at the $1.25 an hour the runs are
held under, with a row in three left without a result at that memory
and time. That is past the $100 a month the runs may spend without
asking, so no full run of the rows has been dispatched, and the
scoreboard counts none of them proved.

What such a run would add to the tests is narrower than its price. A
row leaves nothing to the solver, so Kani follows the one game the test
plays, and a test already stops at a failed assertion, a panic, an
overflow and an index out of bounds on it. What Kani's result has that
the test's has not is that the same game was played on the proofs'
build too, with the stand-ins that build has. So a row's test on the
shipped build, recorded with the fingerprint a Kani result is recorded
with, counts as the row's run, and Kani is kept for the proofs that do
leave something to the solver (decided 2026-12-23 by the goals' owner,
who was asked). The scoreboard still counts Kani's results alone, and
says nothing of the rows' tests until it is changed to.

### What a recorded result is a result of

A proof is of the code it ran on, and the code goes on being written:
by 2026-12-08 the 1,990 results recorded SUCCESSFUL were of the engine
as it was on the day each ran, some of them before the ordered maps,
the events' order and the loop's own gate, and nothing said which. So a
result is now recorded with a fingerprint of the sources it was built
from (`scripts/kani-fingerprint.py`): every source of the engine and the
kernel outside the proofs and the cards' own files, the harness's own
row or function, what the proof files around it hold for every harness
(their macros, types and constants), the functions of those files it
reaches by name, and the files of the cards it names.
`scripts/kani-bounded.py` computes it from the crate it builds, as
it builds, and writes it in the result's line (`on:`);
`scripts/kani-tiers.py` keeps it beside the result in
`scripts/kani/times.txt`. The scoreboard and every ledger count a proof
as proved only while the fingerprint of the sources as they stand is
the one recorded, and count the rest apart, as proved of other sources
and to be run again. A change to any line of the engine makes every
result one of those: which proofs a line of the engine reaches is not
something a script can say. A change to one card's file makes the
results of the harnesses that name the card so, and no others; a row
or a function added to the proofs, or a comment changed, none. The
1,990 have no fingerprint and are all to be run again.

### The rows are tests of the shipped build too

A row of `proofs::through_the_stack` leaves nothing to the solver: its
board, its cast and every answer are written out, and it is one game.
So each is compiled as a test as well (`cfg(any(kani, test))`), and
`cargo test` plays all of them on the engine as it is built for a game:
1,570 rows in under a second (2026-12-08). A test is not the proof. Kani
follows the row through the proofs' build and holds every step to no
panic, no overflow and no read out of bounds; the test plays it once on
the shipped build, which no proof can build, with the maps and the
formatting the proofs' build has others for
(`scripts/kani/differences.tsv`). What the tests are for:

- a row is right before a machine is paid to prove it. The first run
  had 66 of 1,554 rows fail, every one a row that had been written and
  not yet run to a result;
- a row that passes on both builds says the two builds play that game
  alike;
- a change to the engine is held to every row in seconds, which is what
  mutating the engine's code against the rows needs (goal 3).

What the 66 were, and what was done:

- 36 rows of Auras and Curses: an Aura that had resolved was not marked
  as having come under its controller's control this turn, where every
  other permanent is. The engine cleared the mark for Auras, for Curses,
  for a Curse that Bitterheart Witch puts onto the battlefield and for
  a land played. Nothing of the pool reads it off any of them (only a
  creature is held back by it, CR 302.6), and a land that became a
  creature the turn it was played would have attacked. The engine no
  longer clears it.
- 12 rows of mana abilities: the board gave the player nothing to do
  with the mana, and the game loop does not ask a player with nothing
  but mana to make. The board has an instant in their hand now.
- 8 rows of the four cards cast by exiling creature cards from a
  graveyard: their rows of a mana short and of another time were refused
  for want of the cards to exile, not for the reason they named. They
  have a family of their own, which pays the cost and has rows of the
  cost not paid.
- 6 rows of Grave Bramble, Manor Gargoyle and Scourge of Geier Reach:
  the rows did not read "Defender, protection from Zombies" as a line
  with defender on it, "has indestructible as long as it has defender",
  or "+1/+1 for each creature your opponents control".
- 2 rows of Evil Twin, which is no 0/0 once it has entered: it has a
  family by hand, of what it copies and of the ability it has as a copy.
- a row of Prey Upon cast with the wrong creature named first, which
  expected the cast to stand: the engine undoes it (CR 601.2), and the
  row says so now.
- a row of the turn's end, wrong since the boards were made of cards.

### What the rows written since have found

Each family of rows is run as tests before it is kept, and then with
some of its expectations changed, to see the rows that should fail do
and no others. Three families failed as written on the engine, and one
rule the rows lean on is not the rule as it now stands:

- A token that died left its id in its owner's graveyard order after
  it had ceased to exist (CR 111.7): found by the rows of "when a
  creature dies", fixed in 9e1299b9, with an invariant that every id
  in a graveyard's order is a card in that graveyard.
- A token put onto the battlefield attacking (Geist of Saint Traft's
  Angel, Kessig Cagebreakers' Wolves) was marked as not having come
  under its controller's control this turn. It is attacking without
  having been declared (508.4c) and is still held from a `{T}` cost
  (302.6, 602.5a): a Wolf untapped again and handed a Blazing Torch
  could have thrown it the turn it was made. Found by the rows of
  those two cards, fixed in d7fac085.
- Unbreathing Horde ("If this creature would be dealt damage, prevent
  that damage and remove a +1/+1 counter from it.") lost a counter for
  each source that dealt it damage at the same time: one with two
  counters, blocked by two creatures, was a 0/0 and died. Its ruling
  of 2011-09-22 has one counter removed "no matter how much damage is
  prevented" (CR 615.5, 615.13). Found by the row of the Horde in a
  double block, fixed in 17beceee: the effect takes all the damage
  queued for the creature with the event it is applied to. A test of
  an older bug had been written on the two-counter behaviour and was
  moved to a board that still asks what it asked.
- The engine asked the attacking player, as blockers were declared, for
  the order damage is assigned among two or more creatures blocking one
  attacker, and had each assigned lethal damage before the next was
  assigned any. The Comprehensive Rules effective 2026-11-06 list
  "Damage Assignment Order" as obsolete: the attacker's controller
  divides the damage among the blockers as they choose as it is dealt
  (510.1c), and 509.2 is the active player's priority. So a 4/4 blocked
  by two 3/3s may assign 2 and 2 by the rules and could not by the
  engine, and the choice was made before the players could respond where
  the rules make it after (#982). The order is gone from the engine,
  the kernel's contract and every seat, and what is asked is one
  blocker's amount at a time, any amount, with lethal damage to every
  blocker needed only for what tramples over (702.19b). Held by the
  rows of two blockers (`a_double_block`, `two_double_blocks`), the
  kernel's proof of `divide`, and the reference model's double blocks.
- Open: Ghost Quarter's "Its controller may search their library for
  a basic land card, put it onto the battlefield, then shuffle." is
  asked as one question, a basic land card or none, and none is taken
  as not searching: the library is not shuffled. The rules also let
  that player search and find nothing (701.23b), which shuffles,
  whether a basic land card is in the library or not; the engine
  offers no way to do that, and with no basic land card there asks
  nothing. Every outcome the engine produces is one the rules allow;
  one the rules allow is missing. The rows of Ghost Quarter
  (`ghost_quarter_destroys_a_land_and_its_controller_does_not_search`,
  `ghost_quarter_destroys_a_land_whose_controller_has_no_basic_land_card_to_find`)
  hold the engine to what it does. Offering it is a second question
  at every seat, and is not done yet.

## The goals

**0. A scoreboard.** `scripts/verification-scoreboard.py` writes
`reports/verification-scoreboard.md` from the sources and the recorded
results: for each of the 270 cards, whether it has a proof through the
stack, how many cases, and its mutants killed; and the counts for goals
3 to 6. Done when it runs in CI and fails on a number that went the
wrong way.

**1. Every card is proved through the game, not through its hook.** A
spell: in its owner's hand, cast by the engine (targets checked, cost
paid), each player passes, resolved off the stack by the engine, the
state-based actions and triggers checked, each step as the game loop
plays it (`proofs::through_the_stack`). A permanent: cast the same way,
and its triggered and activated abilities put on the stack and resolved
by the engine, not called. Baseline 0 of 270. Done at 270, or with each
card that is not listed beside the measurement that says why. The 604
hook harnesses go as each card's replacement proves.

One part is not there yet, and is this goal's to close: the action is
named by the proof and not taken from `legal_actions`, which alone was
past 11 GB before the fix above. Four rows now have the engine's own
loop (`engine::resume_game_loop`) play each action, the proof only in
the seat: the actions offered, the refusal of one not offered,
`submit_action` with its copy. They are being measured on the rented
machine; if the loop fits, every row is to be played that way and the
naming of actions goes. (The other part that was here, a spell after
which a creature dies, is closed by that fix.)

**2. No card's proof is one scenario.** Each card's proofs through the
stack cover at least: each player casting; each kind of thing its text
lets it target, under each player; one thing its text does not let it
target, refused at the cast (CR 601.2c); for a spell with a target, the
target gone or made illegal before it resolves (608.2b); every amount
its text reads (X, "for each", a count) at none, one and more; and a
second permanent on each side that must come out untouched. A value
the solver cannot hold open is a harness for each value. Baseline: no
card. Done when the scoreboard shows every card with every row that
applies to it.

**3. The proofs are shown to catch wrong cards.** For each card, its
code is changed one way at a time (a number, a player, a zone, a filter,
a line removed), and the card's proofs and small-board checks must
fail. Baseline: not measured. Done when every such change to every card
is caught, or is shown to change nothing a game can see.

**4. No engine proof rests on an unchecked stand-in.** For each of the
165 engine functions some proof stands in for, either the proof runs
the function itself (the fix above may let many), or the stand-in has a
proof that it answers as the function does for what the proof asks.
Baseline 165 unchecked. Done at 0.

**5. Intent from someone else.** The Oracle cache holds 578 official
rulings on 175 of these cards. Each is either played through the engine
and holds, or is marked as not a statement about behaviour. Baseline:
not tracked. Done when all 578 are accounted for.

Counted on 2026-11-28 (`scripts/kani-rulings.py`, ledger
`scripts/kani/rulings.tsv`, a row a ruling): the 578 are not all of
these cards. 448 are, on 154 cards of the pool; 128 are of 21 cards the
cache holds and the engine does not (looked up for other reasons), and
are listed as that; and 2 are in the cache twice. So the count to
account for is 448, each row of which names the proofs that play it or
has none yet: 0 have. Whether the cache has every ruling there is for a
card is not something the ledger can say.

**6. Nothing left open.** The 12 engine proofs that do not finish, One-
Eyed Scarecrow (the one card with no engine proof), and `submit_action`
with its copy. First tried again with the fix above; what still does
not fit is a question of memory, and is what a larger machine is for.

**7. Every card on the small boards.** 129 of the pool's permanents can
be pieces of the exhaustive small boards; the other 70 (Auras,
Equipment, double-faced cards, upkeep and end-step triggers and the
rest) are only ever the card being played. Done when all are pieces,
and when the boards of three pieces have been played whole for every
check, which is hundreds of core-hours.

## What airtight takes (asked 2026-11-27)

Where the coverage is thin, said plainly. Of 501 proofs through the
game written, 14 are proved and the rest are running. They cover 50
spells and 108 creatures arriving on the battlefield; no ability of any
permanent, no combat, and no turn but the one a spell is cast in. Each
is one fixed board. A spell's proof pays the cost the engine's own data
gives the card. Nothing shows the proofs would notice a wrong card. And
the program a proof checks is not quite the one shipped.

Seven layers close that, each with a number to count. The pool, counted
from its source: 270 cards, 77 with a triggered ability, 53 with an
activated one, 50 with a static effect, 28 with flashback, 20
double-faced, 20 with a mana ability.

**A. Every ability of every card, through the game.** The Oracle's text
for a card is its abilities, a line each. A script lists them; each line
is claimed by a proof through the loop (a trigger put on the stack by
the engine and resolved by it, an ability activated as an action, a
static effect read back through the layers while its source is there
and gone when it is not), or marked reminder text. Counted: lines
claimed of lines printed, by `scripts/kani-claims.py` from the ledger
`scripts/kani/claims.tsv`, which has a row for each face's frame (cost,
type line, power and toughness) and each line of its text, and is on the
scoreboard. Counted on 2026-11-28, a frame being two lines (its cost,
if it has one, and its type line): 998 lines on the 270 cards (253
costs, 290 type lines, 455 lines of text; 5 more are reminder text
alone). 595 are claimed (571 before the Equipment's equip rows, which
added 16 lines: 10 "Equip {N}" and the 6 lines of what the equipped
creature gets or has that are read whole; and before the rows of
tapping for mana, which added the 8 lines that are "{T}: Add" given
mana and a card's only mana ability, the five basic lands' being their
type lines'; 635 with the Werewolves' rows, below), on 219 cards: the cost and the type line of
each of the 157 permanents that are cast and have rows (108 creatures;
31 artifacts, enchantments and planeswalkers; 18 Auras) and of each of
the 50 spells, the type line of each of 12 lands (played, and not played
when it may not be), and 145 lines of text: 49 of the creatures' keyword
lines (48 of which wait on the keyword's rule, layer B), 72 lines of the
spells, each Aura's "Enchant creature" or "Enchant player" (cast at
that it is attached to it, and it is not cast at something else), and
the 6 lines of Auras that are "Enchanted creature gets +A/+B", "has" a
keyword, or both and no more. None is proved, the rows being unrun. No
other ability of a permanent is claimed, and no back face. Still with no
row: 32 permanents (29 with something happening as they enter, 5 of them
lands and one an Aura; 3 creatures of power */*) and 19 instants and
sorceries.

The twelve cards whose faces transform them at an upkeep by the spells
cast the turn before (the Werewolves) have six rows each, written from
the Oracle: on the battlefield at the end of a turn with so many spells
cast in it, the turn ended through the engine's own steps, the card has
transformed at the next upkeep or has not, and has the characteristics
the Oracle prints for the face it is then on. They claim both faces'
transform lines and the back face's type line and keyword lines: 40
lines.

**B. The rules the cards lean on, each proved once through the loop.**
A creature's row says it has flying; what flying does is the engine's,
and is proved of the engine once: combat for each of the fifteen
keywords (attackers, blockers, damage, first and double strike, trample,
deathtouch, lifelink, the evasions, vigilance, haste, defender), the
turn (untap, upkeep, draw, cleanup: damage wears off, an effect "until
end of turn" ends, summoning sickness lifts), two spells on the stack,
countering, tokens, lands and mana abilities, the state-based actions.
Counted: rules proved of a written list of the rules the pool uses.

What there was before (read through on 2026-11-28, by an agent, and to
be checked again rule by rule as each is written): the older proofs of
combat, the turn and the state-based actions each call one function of
the engine with the functions under it stood in for, and none plays an
action. Seven things had no proof of any kind: menace and the least
number of blockers, deathtouch with trample, haste lifting summoning
sickness, playing a land, the mana pools emptying, the end of combat,
and a combat damage step as a whole.

Begun on 2026-11-28 in `through_the_stack/rules.rs`: 34 rows over 14
rules, each a combat the engine runs from the beginning of combat step
(each player passes, it asks for attackers, then blockers, and deals the
damage), the whole game compared after. Who may attack (tapped,
summoning sick, haste, defender, vigilance), who may block whom (tapped,
flying, reach, intimidate), and what the damage does (unblocked,
blocked, first strike, double strike, deathtouch, lifelink,
indestructible), with hexproof by a spell. A row's name begins with its
rule, and a keyword line of a card counts as proved when every row of
the keyword's rule is. Added the same day: trample (the engine asks how
much the blocker is assigned, and is answered), two blockers on one
attacker (it asks their order), and menace: 44 rows over 16 rules. And
the turn around a combat, a seventeenth: the end step through cleanup
(damage off, effects until end of turn ended, mana lost) and the next
player's untap into their upkeep; the draw step, and none in the first
turn for the player on the play; a hand of eight discarded to seven: 4
rows. For those `play` has the rest of the loop's body: where no player
has priority and nothing is asked, the step is ended and the next
begun, as in cleanup and untap. Not yet written: a planeswalker
attacked, three or more blockers, and the phases of a turn in their
whole order. None is run.

**C. Each proof airtight in itself.**
1. The whole state compared before and after, every object and player,
   and only what the text says may differ: "and nothing else" checked,
   where now a neighbour and the life totals are.
2. What the text does not mention left open to the solver (life totals,
   damage, tapped, counters, what stands beside), so a proof is of every
   such board and not of one.
3. Every action played by the engine's own loop from the actions it
   offers. Done in source on 2026-11-28 for every row: `play` is the
   body of the loop for one decision (what is checked before priority,
   `legal_actions`, the action only if `permits` has it, the action,
   priority handed on), where it named its action to the engine
   unasked. That mattered: the engine refuses a spell at the wrong time
   only by not offering it, and a creature card cast in the other
   player's turn had gone on the stack. A flashback cast now names its
   flashback cost, the Oracle's, as the cast the engine offers does.
   What made `legal_actions` too big to ask was four small tables kept
   in `HashMap`: measured on one board (a creature card in hand, its
   mana in the pool), asking and checking the offer ran out of memory at
   11 GB after 2,359,953 steps of symbolic execution with them, and
   proves in 68 s (633,888 steps) with ordered maps; the same in the
   other player's turn, where the cast is not offered, in 52 s. The
   loop itself for one decision (`resume_game_loop`, which plays the
   answer on a copy of the game) still ran out of 11 GB, after 1,346 s:
   four rows are played that way, for a larger machine.
4. A spell cast for the Oracle's cost, as the creatures' rows are, and
   its flashback cost the same. Done for every cast of every row
   (`through_the_stack/oracle.rs`); to be proved.
5. What must be refused, written from the Oracle for every card: one
   mana short, at the wrong time (a sorcery in response, a creature
   without flash in the other player's turn), at each kind of thing its
   text does not name. Written for the 108 creatures with rows: one
   mana short, and the other player's turn and the caster's upkeep,
   where the one of them with flash (Ambush Viper) is cast and the 107
   without are refused. (The commit that added them says six have
   flash; one does. The pool's other two creatures with flash do
   something as they enter and have no rows yet.) And for the 50 spells
   with rows: each cast for one mana less than its cost, and each of
   the 18 with a flashback row flashed back for one less than its
   flashback cost, on the board and with the cast of the card's own
   first row (`through_the_stack/short.rs`, 68 rows written by
   `scripts/kani-printed-rows.py`). And each of 46 of them cast in the
   other player's first main phase and in its caster's own upkeep, from
   its hand and with flashback: an instant is its own row over again at
   that time and a sorcery is refused (`through_the_stack/times.rs`, 128
   rows; the other four are instants whose first row is already cast in
   the other player's turn). A sorcery cast with a spell on the stack is
   not yet a row. To be proved; and a sorcery's refusal will not be until
   `play` asks the engine what it offers (C.3): the engine refuses a
   cast at the wrong time by not offering it, which the rows' `play`
   does not yet ask.

**D. Cards together.** A card alone on a board of blanks says little of
how it meets the other 269.
1. By proof, the meetings that have a rule: every targeted spell and
   ability at a hexproof, a protected, an indestructible and a
   regenerating permanent; every death trigger at every way to die;
   every static effect beside every other (the layers).
2. By exhaustion, the rest: every pair of the pool's cards, then every
   three, played whole on small boards against the reader of card text
   (`card_semantics`), which is a second implementation written from
   the Oracle. 129 of 199 permanents can be pieces now (goal 7); boards
   of three are hundreds of core-hours, which a rented machine has.

**E. Evidence the proofs catch a wrong card.** Goals 3 and 5: each
card's code, and the engine's rules, changed one way at a time, and
every change must fail a proof or a small-board check or be shown to
change nothing; the 578 official rulings played.

**F. What the proofs themselves rest on.**
1. The engine differed in a proof build in 31 places (`cfg(kani)`) in
   11 files. Each is removed, or shown to change nothing a game reads.
   The first is gone: the events' field order, 3 of the 31, so 28 are
   left. (The commit that removed it says 30; it miscounted.)
2. `scripts/precise-enums.py` rewrites every program before it is
   checked, on an argument in prose that nothing observable changes;
   today's fault in it was of the harmless kind (proofs too slow, not
   proofs too easy). On a machine with the memory, proofs are run as
   built, without it, and any that disagree are a fault in the script.
3. The 165 stand-ins (goal 4), the five things taken out of a proof
   through the game (formatting, the log, an object's name, the
   allocator's growing and freeing: no rule may read them, which is to
   be checked and not assumed), and the open proofs (goal 6).

**G. Kept true.** The scoreboard counts A to F and runs in CI; rows
written by a script are checked against it; a change to a card runs
that card's proofs; the whole set is run on a rented machine on a
schedule.

In order: finish what is running and run the 2,000 older proofs again
with today's fix; then C.1, C.4 and C.5, which are cheap and make every
later proof worth more; then B, which every permanent's ability needs;
then A, the largest; D.2 beside them, since it only needs machines; E
once A has something to test; F throughout.

## What this will not be

A proof that the engine implements the rules for every game of any
length on any board. That is a different kind of work (a specification
of the whole game and a deductive proof of 50,000 lines against it),
measured in person-years. The kernels proved without bounds in Verus
(mana payment, power and toughness, the state-based predicates, turn
structure, blocks) are the part of it that exists. What the goals above
give is every card through the real game on bounded boards by proof,
every card on every small board by exhaustion, and evidence, by
mutation and by the rulings, that those would notice a wrong card.
