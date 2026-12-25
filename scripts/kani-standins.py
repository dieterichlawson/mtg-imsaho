#!/usr/bin/env python3
"""kani-standins.py [--merge PART | --check | --count]: every function of
the engine a proof stands in for, what the stand-in takes for granted, and
what shows that of the function itself.

A proof of one engine function may put another function in the place of one
it calls (`kani::stub`): one that gives any answer at all, or one that only
writes down that it was called and with what. The proof is then of the
caller alone, and says something of the game only as far as the function
that was taken out does what the stand-in let the caller assume.
`scripts/kani/standins.tsv` has a row for each function, stand-in and file
of proofs they are in: those three, what the stand-in takes for granted of
the function (that it changes nothing and always answers the same while the
state does; that what it does is what it was called for, and nothing the
caller reads afterwards), and what shows it, `; ` between them, each named
as the ledger of the rules names its own (`scripts/kani-rules.py`): a
regular expression that a whole name of a harness (`proofs::...`) or of a
test (`tests/FILE::NAME`) must match. `-` is nothing yet.

The seven functions outside the rules are not listed: `format!`, an object's
name for the log, that of the source of what resolves (the log and the
heading of a question have it, and nothing else), the names of several cards,
the log, and the allocator's growing and freeing, which `proofs::cards` says
why of each (that no rule reads the log is held by `no_rule_reads_the_game_log`).

The last two columns are written by hand, by whoever writes the proof, and
kept when the file is written again. A stand-in counts as accounted for when
a proof is named for it, and as checked when every one it names passed on
the sources as they stand; a function is checked when each of its stand-ins
is.

With no argument, writes the file again from the source and from what it
has. With --merge PART, takes the last two columns of a file of such rows
first. With --check, exits 1 if the file is not what that would write, a row
names a proof that is not there, or one names a proof and does not say what
is taken for granted. With --count, prints the numbers.
"""
import glob, importlib.util, os, re, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LEDGER = f'{ROOT}/scripts/kani/standins.tsv'
PROOFS = f'{ROOT}/mtg-engine/src/proofs'
HEAD = ('# Written by scripts/kani-standins.py from the proofs\' source; the last two columns are kept.\n'
        '# function\tstand-in\tproofs in\ttakes for granted\tshown by\n')
OUTSIDE = ('fmt::format', 'obj_name', 'resolving_source_name', 'engine::card_list', 'GameState::log', 'grow_impl', 'deallocate')


def load(name):
    spec = importlib.util.spec_from_file_location(name.replace('-', '_'), f'{ROOT}/scripts/{name}.py')
    module = importlib.util.module_from_spec(spec)
    saved, sys.argv = sys.argv, [f'{name}.py']
    spec.loader.exec_module(module)
    sys.argv = saved
    return module


def stand_ins():
    """(function, stand-in, file of proofs), sorted, each once."""
    found = set()
    for f in glob.glob(f'{PROOFS}/**/*.rs', recursive=True):
        for m in re.finditer(r'kani::stub\(\s*\$?(?:crate::)?([\w:]+)\s*,\s*\$?([\w:#]+)\s*\)', open(f).read()):
            if not any(o in m.group(1) for o in OUTSIDE):
                found.add((m.group(1), re.sub(r'^(crate::proofs::|super::)+', '', m.group(2)), os.path.relpath(f, PROOFS)))
    return sorted(found)


def read(path):
    return [line.rstrip('\n').split('\t') for line in open(path) if not line.startswith('#') and line.strip()]


def render(part=None):
    old = {tuple(r[:3]): r[3:] for r in (read(LEDGER) if os.path.exists(LEDGER) else [])}
    here = stand_ins()
    for r in read(part) if part else []:
        if len(r) != 5 or tuple(r[:3]) not in here:
            sys.exit(f'{part}: no such stand-in: {r[:3]}')
        old[tuple(r[:3])] = r[3:]
    rows = [[*key, *old.get(key, ['-', '-'])] for key in here]
    return HEAD + ''.join('\t'.join(r) + '\n' for r in rows), rows


def shown_by(row):
    return [] if row[4] == '-' else [p.strip() for p in row[4].split(';') if p.strip()]


def numbers(rows=None, proofs=None):
    """(functions stood in for, those of them accounted for, those checked;
    stand-ins, those accounted for)."""
    rows = rows if rows is not None else render()[1]
    proofs = proofs or load('kani-rules').Proofs()
    functions = {r[0] for r in rows}
    unaccounted = {r[0] for r in rows if not shown_by(r)}
    unchecked = {r[0] for r in rows if not shown_by(r) or not all(map(proofs.passed, shown_by(r)))}
    return (len(functions), len(functions - unaccounted), len(functions - unchecked),
            len(rows), sum(1 for r in rows if shown_by(r)))


def main():
    part = sys.argv[2] if sys.argv[1:2] == ['--merge'] and len(sys.argv) == 3 else None
    if part is None and sys.argv[1:] not in ([], ['--count'], ['--check']):
        sys.exit(__doc__)
    text, rows = render(part)
    if sys.argv[1:] == ['--check']:
        if not os.path.exists(LEDGER) or open(LEDGER).read() != text:
            sys.exit('scripts/kani/standins.tsv is not what scripts/kani-standins.py writes: run it')
        ledger, bad = load('kani-rules'), []
        known = ledger.names()
        for r in rows:
            bad += [f'{r[0]} <- {r[1]}: no proof is {p}' for p in shown_by(r) if not ledger.matching(p, known)]
            if shown_by(r) and r[3] == '-':
                bad.append(f'{r[0]} <- {r[1]}: does not say what is taken for granted')
        if bad:
            sys.exit('\n'.join(bad))
    elif sys.argv[1:] != ['--count']:
        with open(LEDGER, 'w') as f:
            f.write(text)
    functions, accounted, checked, stand_in, named = numbers(rows)
    print(f'{functions} functions of the engine stood in for, {accounted} accounted for, {checked} checked; '
          f'{stand_in} stand-ins, {named} with a proof named')


if __name__ == '__main__':
    main()
