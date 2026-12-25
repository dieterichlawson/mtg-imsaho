#!/usr/bin/env python3
"""sweeps.py: whole families of the independent reader of card text, played
in shares, and the record of them.

`mtg-engine/tests/card_semantics.rs` reads each card's Oracle text and holds
the engine to it. `cargo test` plays a small share of its largest families;
the whole of one is every board, target, answer and order of its range, and
takes hours, so it is dealt out: `CARD_SEMANTICS_SHARD=K/N` plays share K of
N, the first being 0, and the shares together are the whole, each game in one
of them.
FAMILIES below names each family's test, what asks for the whole of it, and
in how many shares it is played.

A share prints, and this reads:

    sweep: TEST | RANGE, share K of N | boards B | games G | disagreements D
    range: CARD | WHAT IT WAS PLAYED OVER | games G
    pairs: CARD | partners P of 270 | games G
    no pair: CARD + CARD | WHY

`scripts/kani/sweeps.tsv` is the record, of what the runs printed and nothing
else: for each family its test, its range, its boards, games and
disagreements over all its shares, how many those were, and the fingerprint
of the sources they ran on (`scripts/native-rows.py`: the engine, every card,
the test's file and what the tests share, and the Oracle texts); and for each
card the range it was played over and with how many partners. A family counts
for the code as it stands only while the fingerprint is that of the code, and
only whole: with every share there, and no game in which the engine and the
text disagreed.

    sweeps.py jobs [FAMILY...]    the shares to run, as the JSON of a
                                  GitHub matrix (all families, if none named)
    sweeps.py run BINARY FAMILY K/N DIR
                                  play one share with the test binary, and
                                  keep what it printed in DIR
    sweeps.py record DIR          add up the shares kept in DIR and write
                                  their families into the record; refuses a
                                  family with a share missing or failed
    sweeps.py --check             exit 1 unless every family is whole, without
                                  a disagreement, and of the code as it stands
    sweeps.py --count             how much of it is

`.github/workflows/tests.yml`, run by hand with `sweeps`, plays them on
GitHub's machines and gives the record back.
"""
import collections, glob, importlib.util, json, os, re, subprocess, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
RECORD = f'{ROOT}/scripts/kani/sweeps.tsv'
CARDS = 270
HEAD = ('# Whole families of mtg-engine/tests/card_semantics.rs, played in shares\n'
        '# (scripts/sweeps.py): what the runs printed, added up, and the fingerprint of the\n'
        '# sources they ran on.\n')

# The families: the test, what asks for the whole of it, how many shares.
# None yet: they come with the reader that prints these lines.
FAMILIES = {
}


def load(name):
    spec = importlib.util.spec_from_file_location(name.replace('-', '_'), f'{ROOT}/scripts/{name}.py')
    module = importlib.util.module_from_spec(spec)
    saved, sys.argv = sys.argv, [f'{name}.py']
    spec.loader.exec_module(module)
    sys.argv = saved
    return module


def fingerprint():
    name = 'tests/card_semantics::every'
    return load('native-rows').fingerprints([name])[name]


def run(binary, family, share, into):
    test, asks, _ = FAMILIES[family]
    before = fingerprint()
    done = subprocess.run([binary, '--exact', test, '--nocapture', '--test-threads=1'], cwd=f'{ROOT}/mtg-engine',
                          env={**os.environ, **asks, 'CARD_SEMANTICS_SHARD': share},
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors='replace')
    said = [l for l in done.stdout.splitlines() if re.match(r'(sweep|range|pairs|no pair): ', l)]
    if done.returncode or '1 passed' not in done.stdout or fingerprint() != before:
        print(done.stdout[-20000:])
    os.makedirs(into, exist_ok=True)
    k, n = share.split('/')
    with open(f'{into}/{family}.{k}.of.{n}.txt', 'w') as f:
        f.write(f'family: {family}\nshare: {share}\non: {before}\nexit: {done.returncode}\n'
                f'passed: {int("1 passed" in done.stdout)}\n' + ''.join(l + '\n' for l in said))
    print('\n'.join(l for l in said if l.startswith('sweep: ')))
    sys.exit(done.returncode or '1 passed' not in done.stdout)


def add_up(kept):
    """One family's shares, as [`run`] kept them: its lines of the record,
    or what is wrong with them."""
    family = kept[0]['family']
    test, _, shares = FAMILIES[family]
    got = sorted(int(s['share'].split('/')[0]) for s in kept)
    of = {s['share'].split('/')[1] for s in kept}
    if of != {str(shares)} or got != list(range(shares)):
        missing = sorted(set(range(shares)) - set(got))
        return None, f'{family}: {len(got)} shares of {"/".join(sorted(of))}, {shares} asked for; missing {missing[:20]}'
    if bad := [s['share'] for s in kept if s['exit'] != '0' or s['passed'] != '1']:
        return None, f'{family}: failed in shares {bad[:20]}'
    if len({s['on'] for s in kept}) != 1:
        return None, f'{family}: shares of different sources'
    ranges, totals = set(), collections.Counter()
    over, partners, never = {}, {}, {}
    for s in kept:
        sweeps = [l for l in s['said'] if l.startswith('sweep: ')]
        if len(sweeps) != 1:
            return None, f'{family}: share {s["share"]} printed {len(sweeps)} sweep lines'
        m = re.fullmatch(r'sweep: (\S+) \| (.*) \| boards (\d+) \| games (\d+) \| disagreements (\d+)', sweeps[0])
        if not m or m.group(1) != test:
            return None, f'{family}: not this family\'s line: {sweeps[0]}'
        ranges.add(re.sub(r',? ?share \d+ of \d+', '', m.group(2)))
        for what, n in zip(('boards', 'games', 'disagreements'), m.groups()[2:]):
            totals[what] += int(n)
        for l in s['said']:
            if m := re.fullmatch(r'range: ([^|]+) \| (.+) \| games (\d+)', l):
                was = over.setdefault(m.group(1), [m.group(2), 0])
                if was[0] != m.group(2):
                    return None, f'{family}: two ranges of {m.group(1)}: {was[0]} / {m.group(2)}'
                was[1] += int(m.group(3))
            elif m := re.fullmatch(r'pairs: ([^|]+) \| partners (\d+) of \d+ \| games (\d+)', l):
                was = partners.setdefault(m.group(1), [0, 0])
                was[0] += int(m.group(2))
                was[1] += int(m.group(3))
            elif m := re.fullmatch(r'no pair: ([^|]+) \+ ([^|]+) \| (.+)', l):
                never[tuple(sorted(m.groups()[:2]))] = m.group(3)
            elif not l.startswith('sweep: '):
                return None, f'{family}: not a line this reads: {l}'
    if len(ranges) != 1:
        return None, f'{family}: shares of different ranges: {sorted(ranges)[:3]}'
    if totals['disagreements']:
        return None, f'{family}: {totals["disagreements"]} disagreements'
    # A card's partners are all the cards but those the family names as never
    # played with it.
    for card, (n, _) in partners.items():
        without = sum(card in pair for pair in never)
        if n + without != CARDS:
            return None, f'{family}: {card} was played with {n} partners and named {without} it was not, of {CARDS}'
    lines = [('sweep', family, test, ranges.pop(), totals['boards'], totals['games'], totals['disagreements'], shares, f'on:{kept[0]["on"]}')]
    lines += [('range', family, card, what, n) for card, (what, n) in sorted(over.items())]
    lines += [('pairs', family, card, n, games) for card, (n, games) in sorted(partners.items())]
    lines += [('no pair', family, a, b, why) for (a, b), why in sorted(never.items())]
    return ['\t'.join(map(str, l)) for l in lines], None


def recorded():
    """The lines of the record, by family."""
    found = collections.defaultdict(list)
    if os.path.exists(RECORD):
        for l in open(RECORD):
            if l.strip() and not l.startswith('#'):
                found[l.split('\t')[1]].append(l.rstrip('\n').split('\t'))
    return found


def record(kept_in):
    families = collections.defaultdict(list)
    for path in sorted(glob.glob(f'{kept_in}/**/*.txt', recursive=True)):
        lines = open(path).read().splitlines()
        head = dict(l.split(': ', 1) for l in lines[:5])
        families[head['family']].append({**head, 'said': lines[5:]})
    now, wrong = {f: ['\t'.join(l) for l in of] for f, of in recorded().items()}, []
    for family, kept in families.items():
        lines, why = add_up(kept)
        if why:
            wrong.append(why)
        else:
            now[family] = lines
            print(f'{family}: ' + lines[0].replace('\t', ' | '))
    with open(RECORD, 'w') as f:
        f.write(HEAD + ''.join(l + '\n' for family in FAMILIES for l in now.get(family, [])))
    print('\n'.join(wrong))
    sys.exit(bool(wrong))


def current():
    """The record's families that are whole and of the code as it stands."""
    on = f'on:{fingerprint()}'
    return {f: of for f, of in recorded().items()
            if f in FAMILIES and of[0][0] == 'sweep' and of[0][8] == on and of[0][6] == '0' and int(of[0][7]) == FAMILIES[f][2]}


def played(families):
    """The cards played over a range, and the pairs played."""
    ranged = {l[2] for of in families.values() for l in of if l[0] == 'range' and int(l[4])}
    pairs = set()
    for of in families.values():
        cards = {l[2] for l in of if l[0] == 'pairs' and int(l[4])}
        never = {(l[2], l[3]) for l in of if l[0] == 'no pair'}
        pairs |= {(a, b) for a in cards for b in cards if a <= b and (a, b) not in never}
    return ranged, pairs


def numbers():
    """For the scoreboard: how many cards have a range played, and how many
    pairs of cards are played, each with whether that is all of them; both
    only of families that are whole and of the code as it stands."""
    good = current()
    ranged, pairs = played(good)
    whole = bool(FAMILIES) and set(good) == set(FAMILIES)
    return ((str(len(ranged)), whole and len(ranged) == CARDS), (str(len(pairs)), whole and len(pairs) == CARDS * (CARDS + 1) // 2))


def main():
    args = sys.argv[1:]
    if args[:1] == ['jobs'] and all(a in FAMILIES or a == 'all' for a in args[1:]):
        named = [a for a in args[1:] if a != 'all'] or list(FAMILIES)
        print(json.dumps([{'family': f, 'share': f'{k}/{FAMILIES[f][2]}', 'name': f'{f} {k} of {FAMILIES[f][2]}'}
                          for f in named for k in range(FAMILIES[f][2])]))
    elif args[:1] == ['run'] and len(args) == 5 and args[2] in FAMILIES:
        run(*args[1:])
    elif args[:1] == ['record'] and len(args) == 2:
        record(args[1])
    elif args in (['--check'], ['--count']):
        good = current()
        ranged, pairs = played(good)
        print(f'{len(good)} of {len(FAMILIES)} families whole and of the code as it stands; '
              f'{len(ranged)} of {CARDS} cards over a range, {len(pairs)} of {CARDS * (CARDS + 1) // 2} pairs')
        sys.exit(args == ['--check'] and (not FAMILIES or set(good) != set(FAMILIES)))
    else:
        sys.exit(__doc__)


if __name__ == '__main__':
    main()
