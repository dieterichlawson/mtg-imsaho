#!/usr/bin/env python3
"""kani-rulings.py [--check | --count]: every official ruling the Oracle
cache holds, and the proofs through the game that account for each.

`scripts/kani/rulings.tsv` has a row for each ruling in
`data/oracle_cache.json` (from Scryfall, which `scripts/oracle_lookup.py`
keeps): the module of the card it is of, the card's name, the ruling's
date, its text, and what accounts for it. That is one of:

- proofs that play the situation the ruling describes through the engine
  and hold what comes of it to what the ruling says, `; ` between them,
  each named as the ledger of the rules names its own
  (`scripts/kani-rules.py`): a regular expression that a whole name of a
  harness (`proofs::...`) or of a test (`tests/FILE::NAME`) must match;
- `OVERTAKEN: ...`: the rules in force say otherwise than the ruling, and
  which rule does; and, after ` BY `, the proofs that play what it says now;
- `OTHER GAMES: ...`: it says something only of a game this engine does not
  play (more than two players, a card that is not in the pool), and what;
- `-`: nothing accounts for it yet;
- `not in the pool`: the ruling is of a card the engine does not have. The
  cache holds cards looked up for other reasons, and their rulings are
  listed so that every ruling in it is on this list and none is counted
  that the engine could not be held to.

Written by hand, by whoever writes the proof, and kept when the file is
written again. A ruling counts as accounted for when it is not `-`, and as
proved when every proof it names passed on the sources as they stand
(`scripts/kani/times.txt`, `scripts/kani/native.txt`); one of other games
names none, and is as settled as it can be.

What this cannot say is whether the cache has every ruling there is for a
card of the pool: it has what was fetched when the card was.

With no argument, writes the file again from the cache and from what it
has. With --merge PART, takes the last column of rows (card's module, date,
the ruling's text or its beginning, what accounts for it, tab-separated)
from a file first. With --check, exits 1 if the file is not what that would
write, or a row names a proof that is not there. With --count, prints the
numbers.
"""
import importlib.util, json, os, re, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LEDGER = f'{ROOT}/scripts/kani/rulings.tsv'
HEAD = ('# Written by scripts/kani-rulings.py from the Oracle cache\'s rulings; the fifth column is kept.\n'
        '# card\tname\tdate\truling\taccounted for by\n')
NOT_OURS = 'not in the pool'


def load(name):
    spec = importlib.util.spec_from_file_location(name.replace('-', '_'), f'{ROOT}/scripts/{name}.py')
    module = importlib.util.module_from_spec(spec)
    saved, sys.argv = sys.argv, [f'{name}.py']
    spec.loader.exec_module(module)
    sys.argv = saved
    return module


def rulings(claims):
    """(module or `-`, card name, date, text) for every ruling of the
    cache: the pool's cards in the pool's order, then the others by name."""
    cache = json.load(open(f'{ROOT}/data/oracle_cache.json'))['rulings']
    modules = {name: module for module, _, name, _ in claims.load('kani-printed-rows').pool()}
    for name in [n for n in modules if n in cache] + sorted(n for n in cache if n not in modules):
        for ruling in cache[name]:
            text = ' '.join(ruling['text'].split())
            yield modules.get(name, '-'), name, ruling.get('date') or '-', text


def kept():
    found = {}
    if os.path.exists(LEDGER):
        for row in open(LEDGER):
            if not row.startswith('#') and row.strip():
                module, name, date, text, by = row.rstrip('\n').split('\t')
                found[name, date, text] = by
    return found


def render(claims):
    old, rows, seen = kept(), [], set()
    for module, name, date, text in rulings(claims):
        key = (name, date, text)
        if key in seen:
            continue    # the cache has a ruling twice
        seen.add(key)
        was = old.get(key, '-')
        rows.append((module, name, date, text, NOT_OURS if module == '-' else '-' if was == NOT_OURS else was))
    return HEAD + ''.join('\t'.join(r) + '\n' for r in rows), rows


def proofs_of(by):
    """The proofs a last column names."""
    if by.startswith('OVERTAKEN:'):
        by = by.partition(' BY ')[2] or '-'
    elif by.startswith('OTHER GAMES:') or by == NOT_OURS:
        by = '-'
    return [] if by == '-' else [p.strip() for p in by.split(';') if p.strip()]


def merge(path):
    """The ledger's rows with the last column of PART's rows."""
    rows = [line.rstrip('\n').split('\t') for line in open(LEDGER) if not line.startswith('#') and line.strip()]
    n = 0
    for line in open(path):
        if line.startswith('#') or not line.strip():
            continue
        module, date, text, by = line.rstrip('\n').split('\t')
        its = [r for r in rows if r[0] == module and r[2] == date and r[3].startswith(text)]
        if len(its) != 1:
            sys.exit(f'{path}: {len(its)} rulings of {module}, {date}, begin {text[:60]!r}')
        its[0][4] = by or '-'
        n += 1
    with open(LEDGER, 'w') as f:
        f.write(HEAD + ''.join('\t'.join(r) + '\n' for r in rows))
    print(f'{n} rulings of {path}')


def twice():
    """How many rulings the cache has more than once, word for word."""
    cache = json.load(open(f'{ROOT}/data/oracle_cache.json'))['rulings']
    every = [(name, r.get('date') or '-', ' '.join(r['text'].split())) for name, of_it in cache.items() for r in of_it]
    return len(every) - len(set(every))


def numbers(claims=None, rows=None, proofs=None):
    """Rulings in the cache, those of cards not in the pool, those of the
    pool's, and of those the ones accounted for and the ones settled: proved,
    or of other games."""
    claims = claims or load('kani-claims')
    rows = rows if rows is not None else render(claims)[1]
    ours = [r for r in rows if r[4] != NOT_OURS]
    accounted = [r for r in ours if r[4] != '-']
    if accounted:
        proofs = proofs or load('kani-rules').Proofs()
    settled = [r for r in accounted if r[4].startswith('OTHER GAMES:') or proofs_of(r[4]) and all(map(proofs.passed, proofs_of(r[4])))]
    return len(rows), len(rows) - len(ours), len(ours), len(accounted), len(settled)


def main():
    if sys.argv[1:2] == ['--merge'] and len(sys.argv) == 3:
        merge(sys.argv[2])
    elif sys.argv[1:] not in ([], ['--count'], ['--check']):
        sys.exit(__doc__)
    claims = load('kani-claims')
    text, rows = render(claims)
    if sys.argv[1:] == ['--check']:
        if not os.path.exists(LEDGER) or open(LEDGER).read() != text:
            sys.exit('scripts/kani/rulings.tsv is not what scripts/kani-rulings.py writes: run it')
        ledger, bad = load('kani-rules'), []
        known = ledger.names()
        for module, name, date, _, by in rows:
            if by.startswith('OVERTAKEN:') and not re.search(r'\b\d{3}\.\d', by):
                bad.append(f'{name}, {date}: overtaken, and does not say by which rule')
            for pattern in proofs_of(by):
                try:
                    found = ledger.matching(pattern, known)
                except (re.error, AttributeError):
                    found = []
                if not found:
                    bad.append(f'{name}, {date}: no proof is named {pattern}')
        if bad:
            sys.exit('\n'.join(bad))
    elif sys.argv[1:] != ['--count']:
        with open(LEDGER, 'w') as f:
            f.write(text)
    print('%d rulings in the cache (and %d it has twice): %d of cards not in the pool, %d of the pool\'s; %d of those accounted for, %d settled' % (
        (len(rows), twice()) + numbers(claims, rows)[1:]))


if __name__ == '__main__':
    main()
