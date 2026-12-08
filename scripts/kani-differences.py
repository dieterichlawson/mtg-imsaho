#!/usr/bin/env python3
"""kani-differences.py [--check | --count]: every line of the engine's
source that is another in the build the proofs are of, and what shows
that it changes nothing a game does.

The proofs are of the engine built with `cfg(kani)`. Wherever the source
says `cfg(kani)`, `cfg(not(kani))`, `cfg_attr(kani, ...)` or names `kani`
in any other `cfg` (`cfg(any(kani, test))`) outside the
proofs themselves, the program proved is not the program shipped, and a
proof of one says of the other only what the difference lets it.
`scripts/kani/differences.tsv` has a row for each such line (outside
comments): its file, the line and the declaration it is on, and what
accounts for it. That is one of:

- names of proof harnesses, by their paths: proofs that what the proof
  build has there answers as what the shipped build has (the vector the
  proofs keep the objects in is the ordered map the game keeps them in);
- `test:PATH::NAME`: a test of the shipped build that holds the two to
  the same thing where no proof can (a proof cannot build the shipped
  side at all);
- `the proofs' own`: the line brings the proofs in, or gives the compiler
  what they need, and no line of the engine's is another for it;
- `-`: nothing accounts for it yet.

Written by hand and kept when the file is written again. A line counts as
accounted for when it names something, and as proved when every proof it
names last ended SUCCESSFUL (`scripts/kani/times.txt`) and every test it
names is there.

With no argument, writes the file again from the source and from what it
has. With --check, exits 1 if the file is not what that would write, or a
row names a harness or a test that is not there. With --count, prints the
numbers.
"""
import glob, importlib.util, os, re, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LEDGER = f'{ROOT}/scripts/kani/differences.tsv'
HEAD = ('# Written by scripts/kani-differences.py from the engine\'s source; the fourth column is kept.\n'
        '# file\tline\tof\taccounted for by\n')
OWN = "the proofs' own"


def load(name):
    spec = importlib.util.spec_from_file_location(name.replace('-', '_'), f'{ROOT}/scripts/{name}.py')
    module = importlib.util.module_from_spec(spec)
    saved, sys.argv = sys.argv, [f'{name}.py']
    spec.loader.exec_module(module)
    sys.argv = saved
    return module


def differences():
    """(file, the line, the declaration it is on) for each line of the
    engine's source, outside the proofs and outside a comment, that names
    the proofs' build. The declaration is the next line that is neither a
    comment nor an attribute."""
    for crate in ('mtg-engine', 'mtg-kernel'):
        for f in sorted(glob.glob(f'{ROOT}/{crate}/src/**/*.rs', recursive=True)):
            rel = os.path.relpath(f, ROOT)
            if '/src/proofs/' in rel + '/':
                continue
            lines = open(f, errors='replace').read().split('\n')
            for i, line in enumerate(lines):
                code = line.split('//', 1)[0].strip()
                if not re.search(r'\bcfg(_attr)?\(.*\bkani\b', code):
                    continue
                of = next((l.strip() for l in lines[i + 1:] if l.strip() and not l.strip().startswith(('//', '#'))), '')
                yield rel, code, of if not code.startswith('#!') else '(the crate)'


def kept():
    found = {}
    if os.path.exists(LEDGER):
        for row in open(LEDGER):
            if not row.startswith('#') and row.strip():
                f, line, of, by = row.rstrip('\n').split('\t')
                found[f, line, of] = [OWN] if by == OWN else by.split()
    return found


def render():
    old, rows = kept(), []
    for key in differences():
        rows.append(key + (old.get(key) or ['-'],))
    return HEAD + ''.join(f'{f}\t{l}\t{o}\t{" ".join(b)}\n' for f, l, o, b in rows), rows


def tests():
    """The tests there are, as test:FILE::NAME for a file of a crate's
    tests directory and its `fn NAME`."""
    found = set()
    for f in glob.glob(f'{ROOT}/mtg-*/tests/*.rs') + glob.glob(f'{ROOT}/mtg-*/src/**/*.rs', recursive=True):
        for name in re.findall(r'#\[test\]\s*(?:#\[[^\]]*\]\s*)*fn (\w+)', open(f, errors='replace').read()):
            found.add(f'test:{os.path.relpath(f, ROOT)}::{name}')
    return found


def numbers(rows=None):
    """Lines that differ, those accounted for, and those accounted for by
    proofs that are proved and tests that are there."""
    rows = rows if rows is not None else render()[1]
    last = load('kani-claims').results()
    there = tests()
    accounted = [b for _, _, _, b in rows if b != ['-']]
    good = lambda c: c == OWN or (c in there if c.startswith('test:') else last.get(c) == 'SUCCESSFUL')
    return len(rows), len(accounted), sum(1 for b in accounted if all(good(c) for c in b))


def main():
    text, rows = render()
    said = '%d lines of the engine differ in the proofs\' build: %d accounted for, %d by proofs that are proved and tests that are there' % numbers(rows)
    if sys.argv[1:] == ['--count']:
        print(said)
        return
    if sys.argv[1:] == ['--check']:
        if not os.path.exists(LEDGER) or open(LEDGER).read() != text:
            sys.exit('scripts/kani/differences.tsv is not what scripts/kani-differences.py writes: run it')
        harnesses, there = set(load('kani-bounded').list_harnesses(f'{ROOT}/mtg-engine/src')), tests()
        bad = [f'{f}: `{l}` is accounted for by {c}, which is not a harness or a test there is'
               for f, l, _, by in rows for c in by if c not in ('-', OWN) and c not in harnesses and c not in there]
        if bad:
            sys.exit('\n'.join(bad))
        return
    with open(LEDGER, 'w') as f:
        f.write(text)
    print(said)


if __name__ == '__main__':
    main()
