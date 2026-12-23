#!/usr/bin/env python3
"""verification-scoreboard.py [--check FILE]: the numbers of the goal in
`docs/plans/verification-goals.md`, counted from the sources and from the
results recorded under `scripts/kani/`, as Markdown.

The goal has seven items, and the page a table for each. An item is met
when every line of its table says so; a line says so only where what was
recorded is of the sources as they stand (`scripts/kani-fingerprint.py`).
With `--check FILE` (the scoreboard as last committed), exits 1 if a number
has gone the wrong way since: fewer printed lines claimed, more hook
harnesses, more stand-ins, more proofs open, fewer rulings accounted for. A
proof that was waiting to be run and has now been run and did not finish is
not one gone the wrong way: the open proofs may grow by as many as the
proofs not yet run have shrunk.

What is counted:

- 1, the rules: the ledger of every rule of the Comprehensive Rules
  (`scripts/kani-rules.py`, `scripts/kani/rules.tsv`): those read, those
  that can matter to these cards, those of them with a proof that plays
  them, and those the engine is known to deviate from; and the official
  rulings of the pool's cards that a proof accounts for
  (`scripts/kani-rulings.py`, `scripts/kani/rulings.tsv`);
- 2, single games: the rows of `proofs::through_the_stack` that passed as
  tests of the engine as it ships (`scripts/native-rows.py`), and the lines
  the Oracle prints on the cards that such a row claims
  (`scripts/kani-claims.py`, `scripts/kani/claims.tsv`);
- 3, ranges: the rules of the ledger with a proof over a stated range, the
  cards with one (`scripts/kani/sweeps.tsv`, a line for each card), and the
  proofs of the engine's own functions, whose values are left open to the
  prover (`scripts/kani/times.txt`);
- 4, pairs: the pairs of the pool's cards played beside one another
  against the independent reader of card text (`scripts/kani/sweeps.tsv`);
- 5, realism: the harnesses of `proofs::engine_under_card`, which call a
  card's hook directly; the engine functions a proof stands in for with
  `kani::stub`, other than the five outside the rules (`format!`, an
  object's name for the log, the log, the allocator's growing and freeing);
  and the lines of the engine's source, outside the proofs and outside
  comments, that name `kani` in a `cfg`, with how many something accounts
  for (`scripts/kani-differences.py`, `scripts/kani/differences.tsv`);
- 6, teeth: the changes `scripts/mutants.py` makes to the cards and the
  engine, those a proof catches, and those listed with the reason no game
  can see them (`scripts/kani/mutants.tsv`);
- 7, the claim: `reports/verification-claim.md`.

A ledger that is not there yet is said to be uncounted, and its item is not
met.
"""
import collections, glob, importlib.util, os, re, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
THROUGH, HOOK, DECLARED = 'proofs::through_the_stack::', 'proofs::engine_under_card::', 'proofs::cards::'
OUTSIDE = ('fmt::format', 'obj_name', 'GameState::log', 'grow_impl', 'deallocate')


def load(name):
    spec = importlib.util.spec_from_file_location(name.replace('-', '_'), f'{ROOT}/scripts/{name}.py')
    module = importlib.util.module_from_spec(spec)
    saved, sys.argv = sys.argv, [f'{name}.py']
    spec.loader.exec_module(module)
    sys.argv = saved
    return module


def stand_ins():
    """The engine functions some proof replaces, by name."""
    found = set()
    for f in glob.glob(f'{ROOT}/mtg-engine/src/proofs/**/*.rs', recursive=True):
        for m in re.finditer(r'kani::stub\(\s*\$?(?:crate::)?([A-Za-z0-9_:$]+)\s*,', open(f).read()):
            if not any(o in m.group(1) for o in OUTSIDE):
                found.add(m.group(1))
    return found


def proof_only():
    """The places the engine's own source is another under `cfg(kani)`: each
    line outside the proofs, and outside a comment, that names it, by file."""
    found = collections.Counter()
    for crate in ('mtg-engine', 'mtg-kernel'):
        for f in glob.glob(f'{ROOT}/{crate}/src/**/*.rs', recursive=True):
            rel = os.path.relpath(f, ROOT)
            if '/src/proofs/' in rel + '/':
                continue
            for line in open(f, errors='replace'):
                code = line.split('//', 1)[0]
                if re.search(r'\bcfg(_attr)?\(.*\bkani\b', code):
                    found[rel] += 1
    return found


def numbers():
    ledger, kb = load('kani-card-ledger'), load('kani-bounded')
    last = load('kani-claims').results()
    known = ledger.cards()
    by_name = sorted(((n, m) for m, ns in known.items() for n in ns), key=lambda x: -len(x[0]))

    def card_of(h):
        leaf = h.rsplit('::', 1)[1]
        return next((m for n, m in by_name if leaf == n or leaf.startswith(n + '_')), None)

    per = {m: collections.Counter() for m in known}
    unplaced = collections.Counter()
    for h in kb.list_harnesses(f'{ROOT}/mtg-engine/src'):
        kind = 'through' if h.startswith(THROUGH) else 'hook' if h.startswith(HOOK) else 'declared' if h.startswith(DECLARED) else None
        if kind is None:
            continue
        card = card_of(h)
        if card is None:
            unplaced[kind] += 1
            continue
        per[card][kind] += 1
        if kind == 'through' and last.get(h) == 'SUCCESSFUL':
            per[card]['proved'] += 1
    # A harness that has a result and did not prove is open; one recorded
    # as NOT_RUN has been written and not yet run to a result.
    # And one proved of other sources than stand is neither: it is to be
    # run again.
    open_proofs = sorted(h for h, r in last.items() if r not in ('SUCCESSFUL', 'NOT_RUN', 'STALE'))
    not_run = sorted(h for h, r in last.items() if r == 'NOT_RUN')
    stale = sorted(h for h, r in last.items() if r == 'STALE')
    current = sum(1 for r in last.values() if r == 'SUCCESSFUL')
    return per, unplaced, sorted(stand_ins()), open_proofs, not_run, stale, current, len(last)


def ledger_lines(name):
    """The lines of a ledger under `scripts/kani`, split at the tabs, or
    None where it is not there yet."""
    path = f'{ROOT}/scripts/kani/{name}'
    if not os.path.exists(path):
        return None
    return [line.rstrip('\n').split('\t') for line in open(path) if line.strip() and not line.startswith('#')]


def render():
    per, unplaced, stubs, open_proofs, not_run, stale, current, recorded = numbers()
    claims = load('kani-claims')
    lines, claimed, lines_proved = claims.numbers()
    last = claims.results()
    ledger = load('kani-rules')
    proofs = ledger.Proofs(last)
    rules = ledger.numbers(None, proofs)
    differs = proof_only()
    differ_lines, differ_accounted, differ_good = load('kani-differences').numbers()
    assert differ_lines == sum(differs.values()), 'scripts/kani-differences.py and this script count the lines that differ alike'
    rulings = load('kani-rulings')
    in_cache, not_ours, ours, accounted, rulings_proved = rulings.numbers(claims, None, proofs)
    native = load('native-rows')
    rows = native.rows()
    passed = sum(1 for ok in native.current(rows).values() if ok)
    # The proofs of the engine's functions: the harnesses that are no row
    # and call no card's hook.
    of_functions = [h for h in last if not h.startswith((THROUGH, HOOK))]
    functions_proved = sum(1 for h in of_functions if last[h] == 'SUCCESSFUL')
    hooks = sum(c['hook'] for c in per.values()) + unplaced['hook']
    items = []

    def item(name, *lines):
        """An item's table: what is counted, where it stands, where it is
        done, and whether it is there."""
        items.append((name, lines))

    item('1. Rules',
         ('rules of the Comprehensive Rules read, to say whether they can matter to these cards', f'{rules["read"]}', f'{rules["rules"]}',
          rules['read'] == rules['rules']),
         ('those that can matter with a proof that plays them, passed on the code as it stands',
          f'{rules["proved"]} ({rules["named"]} with one written)', f'{rules["matter"]}',
          rules['read'] == rules['rules'] and rules['proved'] == rules['matter']),
         ('known deviations from them', f'{rules["deviate"]}', '0', rules['read'] == rules['rules'] and not rules['deviate']),
         (f'official rulings of the pool\'s cards that a proof plays, passed on the code as it stands, or that say nothing of these games (the Oracle cache has {in_cache + rulings.twice()}, '
          f'{not_ours} of them of cards not in the pool and {rulings.twice()} twice)', f'{rulings_proved} ({accounted} accounted for)', f'{ours}',
          rulings_proved == ours))
    item('2. Single games',
         ('lines the cards print (each face\'s frame and each line of its text) claimed by a game through the engine\'s own loop',
          f'{claimed}', f'{lines}', claimed == lines),
         ('those lines with every such game passed on the build that ships, as the code stands', f'{lines_proved}', f'{lines}', lines_proved == lines),
         ('the games: passed of written', f'{passed}', f'{len(rows)}', passed == len(rows)))
    sweeps = ledger_lines('sweeps.tsv')
    cards = len(per)
    if sweeps is None:
        ranged_cards, pairs = ('not counted yet', False), ('not counted yet', False)
    else:
        ranged_cards, pairs = load('sweeps').numbers()
    item('3. Ranges',
         ('rules of the ledger with a proof over a stated range, passed on the code as it stands',
          f'{rules["ranges_proved"]} ({rules["ranged"]} with one written)', f'{rules["matter"]}',
          rules['read'] == rules['rules'] and rules['ranges_proved'] == rules['matter']),
         ('cards with a proof over a stated range', ranged_cards[0], f'{cards}', ranged_cards[1]),
         ('proofs of the engine\'s functions, their values left open to the prover: proved, of the sources as they stand',
          f'{functions_proved}', f'{len(of_functions)}', functions_proved == len(of_functions)))
    item('4. Pairs',
         ('pairs of the pool\'s cards played on small boards against the independent reader of card text', pairs[0],
          f'{cards * (cards + 1) // 2}', pairs[1]))
    item('5. Realism',
         ('harnesses that call a card\'s hook directly', f'{hooks}', '0', not hooks),
         ('engine functions stood in for unchecked', f'{len(stubs)}', '0', not stubs),
         ('lines of the engine\'s source that are another under `cfg(kani)`, and neither removed nor shown to change nothing',
          f'{differ_lines - differ_good} of {differ_lines}', '0', differ_lines == differ_good))
    mutants = ledger_lines('mutants.tsv')
    if mutants is None:
        item('6. Teeth', ('changes to the cards and the engine that a proof catches, or that are listed with the reason no game can see them',
                          'not counted yet', 'every one', False))
    else:
        made, caught, listed, fresh = load('mutants').numbers()
        item('6. Teeth', ('changes to the cards and the engine that a proof catches', f'{caught}', f'{made - listed}', fresh and caught == made - listed),
             ('changes listed with the reason no game can see them', f'{listed}', '-', fresh))
    claim = os.path.exists(f'{ROOT}/reports/verification-claim.md')
    item('7. Claim', ('`reports/verification-claim.md` says what is proved, within which limits, what it rests on and what is not proved',
                      'written' if claim else 'not written', 'written', claim))
    met = sum(1 for _, ls in items if all(done for *_, done in ls))
    out = ['# Verification scoreboard', '',
           'Counted by `scripts/verification-scoreboard.py`; the goal is in',
           '`docs/plans/verification-goals.md`.', '',
           f'{met} of {len(items)} items are met.', '',
           '| Goal | Now | Done at | Met |', '|---|---|---|---|']
    for name, ls in items:
        out += [f'| **{name}** | | | {"yes" if all(done for *_, done in ls) else "no"} |']
        out += [f'| {what} | {now} | {at} | {"yes" if done else "no"} |' for what, now, at, done in ls]
    out += ['', f'Of the {recorded} proofs written, {current} are recorded as passed on the sources as they stand, {len(stale)} passed on',
            f'other sources and are to be run again, {len(not_run)} are written and not yet run, and {len(open_proofs)} do not finish.', '',
            '## Cards through the game loop', '',
            '| card | games, passed of written | by its hook alone | declared |', '|---|---|---|---|']
    for m in sorted(per):
        c = per[m]
        mark = f'{c["proved"]} of {c["through"]}' if c['through'] else '-'
        out.append(f'| {m} | {mark} | {c["hook"]} | {c["declared"]} |')
    out += ['', '## Engine functions stood in for', '', ', '.join(f'`{s}`' for s in stubs), '']
    out += ['## Where the engine proved is not the engine shipped', '',
            'Lines of the engine\'s source, outside the proofs, that are another under `cfg(kani)`',
            f'(`scripts/kani/differences.tsv` has each, and what shows it changes nothing; {differ_accounted} of {differ_lines} accounted for):', '']
    out += [f'- `{f}`: {n}' for f, n in sorted(differs.items())] + ['']
    return '\n'.join(out), (-hooks, -len(stubs), -len(open_proofs), claimed, accounted), len(not_run)


def main():
    text, now, waiting = render()
    if len(sys.argv) == 3 and sys.argv[1] == '--check':
        was = open(sys.argv[2]).read()
        m = (re.search(r'hook directly \| (\d+)', was), re.search(r'stood in for unchecked \| (\d+)', was),
             re.search(r'and (\d+) do not finish', was), re.search(r'own loop \| (\d+)', was), re.search(r'\((\d+) accounted for\)', was))
        if all(m):
            waited = re.search(r'(\d+) are written and not yet run', was)
            run_since = max(0, int(waited.group(1)) - waiting) if waited else 0
            h, s, o, c, r = (int(x.group(1)) for x in m)
            before = (-h, -s, -o - run_since, c, r)
            worse = [name for name, a, b in zip(('hook harnesses', 'stand-ins', 'open proofs', 'printed lines claimed',
                                                 'rulings accounted for'), before, now) if b < a]
            if worse:
                sys.exit(f'the scoreboard went the wrong way: {", ".join(worse)} (was {before}, now {now})')
    print(text)


if __name__ == '__main__':
    main()
