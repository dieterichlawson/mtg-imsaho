#!/usr/bin/env python3
"""native-rows.py [--record | --check | --count]: what is played on the
engine that ships: the rows of `proofs::through_the_stack` run as tests, and
the tests of `mtg-engine/tests`.

A row is one game with nothing left open: a proof through the game loop
that a solver could only follow, as the test does. So its recorded run is
the test's, on the engine as it is built to be played and not under
`cfg(kani)` (decided with the goal of 2026-12-23, in
`docs/plans/verification-goals.md`; Kani is kept for the proofs that leave
values open). The tests of `mtg-engine/tests` are games too, and whole
families of them (`card_semantics.rs`, `rules_in_force_*.rs`), which the
ledgers of rules and rulings name (`scripts/kani-rules.py`,
`scripts/kani-rulings.py`). `scripts/kani/native.txt` has a line for each:

    PASSED  proofs::through_the_stack::NAME  on:FINGERPRINT  dev release
    PASSED  tests/FILE::NAME  on:FINGERPRINT  dev release
    PASSED  tests/FILE::NAME  on:FINGERPRINT  dev release | RANGE | games N

its result, the fingerprint of the sources it ran on
(`scripts/kani-fingerprint.py`; of a test: the engine, every card, the
test's file, what the tests share, and the Oracle texts), and the builds it
passed in: `dev`, with arithmetic checked for overflow and the engine's
debug assertions on, and `release`, which is what is played. A test that
plays every combination of a range (`mtg-engine/tests/common/every.rs`)
prints the range and how many games that was, and its line keeps them; the
two builds must have played as many. A line counts
for the code as it stands only while the fingerprint is that of the code;
and it counts as passed only if it passed in both.

With no argument, runs everything in both builds and says what failed.
With --record, writes the file too: what the run printed, whatever it
printed. A test that is not run is left out, so that a change to the engine
makes every line old and the whole set is run again. With --check, exits 1
if a row or a test has no passing line of the sources as they stand. With
--count, prints how many have, of how many.

`.github/workflows/tests.yml`, run by hand with `record`, records on GitHub's
machines and gives the file back. `CARGO_TARGET_DIR` is the cargo's own; the builds take the time of a build,
the rows seconds, and `card_semantics.rs` minutes in the dev build.
"""
import collections, glob, importlib.util, os, re, subprocess, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
RECORD = f'{ROOT}/scripts/kani/native.txt'
THROUGH = 'proofs::through_the_stack::'
BUILDS = {'dev': [], 'release': ['--release']}
HEAD = ('# Each row of proofs::through_the_stack, and each test of mtg-engine/tests, run on\n'
        '# the engine as it ships (scripts/native-rows.py --record): its result, the\n'
        '# fingerprint of the sources it ran on (scripts/kani-fingerprint.py), and the\n'
        '# builds it passed in.\n')


def load(name):
    spec = importlib.util.spec_from_file_location(name.replace('-', '_'), f'{ROOT}/scripts/{name}.py')
    module = importlib.util.module_from_spec(spec)
    saved, sys.argv = sys.argv, [f'{name}.py']
    spec.loader.exec_module(module)
    sys.argv = saved
    return module


def rows():
    return [h for h in load('kani-bounded').list_harnesses(f'{ROOT}/mtg-engine/src') if h.startswith(THROUGH)]


def tests():
    """The tests of `mtg-engine/tests`, as the sources write them, but the
    ones never run (`#[ignore]`)."""
    found = []
    for f in sorted(glob.glob(f'{ROOT}/mtg-engine/tests/*.rs')):
        for m in re.finditer(r'#\[test\]((?:\s*#\[[^\]]*\]|\s*//[^\n]*)*)\s*(?:pub )?fn (\w+)', open(f).read()):
            if '#[ignore' not in m.group(1):
                found.append(f'tests/{os.path.basename(f)[:-3]}::{m.group(2)}')
    if twice := sorted(h for h, n in collections.Counter(found).items() if n > 1):
        sys.exit(f'two tests of one name in a file: {twice}')
    return found


def fingerprints(of):
    sources = load('kani-fingerprint').Sources()
    shared = sorted(os.path.relpath(f, ROOT) for f in glob.glob(f'{ROOT}/mtg-engine/tests/common/**/*.rs', recursive=True))
    around = sources.said(' '.join((sources.engine, sources.digest(sources.cards), sources.digest(shared + ['data/oracle_cache.json']))))
    by_file = {}

    def fingerprint(name):
        if not name.startswith('tests/'):
            return sources.of(name)
        file = name[len('tests/'):].split('::')[0]
        if file not in by_file:
            by_file[file] = sources.said(f'{around} {sources.digest([f"mtg-engine/tests/{file}.rs"])}')[:len(sources.engine)]
        return by_file[file]

    return {h: fingerprint(h) for h in of}


def run(build):
    """What came of each in `build`, as the test runner printed it, and the
    ranges those that play every combination of one said they played."""
    out = subprocess.run(['cargo', 'test', '-p', 'mtg-engine', '--lib', '--tests', '--no-fail-fast', *BUILDS[build], '--', '--show-output'],
                         cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors='replace',
                         env={**os.environ, 'CARGO_TERM_COLOR': 'never'})
    results, ranges, file = {}, {}, None
    for line in out.stdout.splitlines():
        if m := re.match(r'\s*Running (?:unittests )?(\S+) \(', line):
            file = m.group(1)
        elif m := re.match(r'test (\S+)(?: - should panic)? \.\.\. (\w+)$', line):
            name = m.group(1)
            # A test in a module of its file is known by the file and its name.
            results[name if file == 'src/lib.rs' else f'{file[:-3]}::{name.split("::")[-1]}'] = m.group(2)
        elif m := re.match(r'every: (\S+) \| ([^|]+) \| games (\d+)$', line):
            ranges.setdefault(f'{file[:-3]}::{m.group(1)}', []).append(f'{m.group(2)} | games {m.group(3)}')
    if 'could not compile' in out.stdout or not results:
        sys.exit(f'{build}: did not build or ran nothing (exit {out.returncode}):\n{out.stdout[-3000:]}')
    tallies = re.findall(r'(?m)^test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored', out.stdout)
    passed, failed, ignored = (sum(int(t[i]) for t in tallies) for i in range(3))
    print(f'{build}: {passed} passed, {failed} failed, {ignored} ignored in {len(tallies)} binaries; exit {out.returncode}', flush=True)
    # A run that ended badly for another reason than a test's failing is none.
    if bool(failed) != bool(out.returncode):
        sys.exit(f'{build}: exit {out.returncode} and {failed} tests failed:\n{out.stdout[-3000:]}')
    return results, {h: ' | '.join(sorted(said)) for h, said in ranges.items()}


def recorded():
    """What the file has: each one's fingerprint, if it passed in every build."""
    found = {}
    if os.path.exists(RECORD):
        for line in open(RECORD):
            p = line.split(' | ')[0].split()
            if len(p) > 2 and not line.startswith('#'):
                found[p[1]] = (p[0] == 'PASSED' and set(p[3:]) >= set(BUILDS), p[2].removeprefix('on:'))
    return found


def current(of=None):
    """Those whose recorded run is of the sources as they stand: whether
    each passed. The rows, if it is not said which."""
    was = recorded()
    now = fingerprints(h for h in (of or rows()) if h in was)
    return {h: was[h][0] for h, on in now.items() if was[h][1] == on}


def main():
    args = sys.argv[1:]
    every = rows() + tests()
    if args in (['--check'], ['--count']):
        good = {h for h, passed in current(every).items() if passed}
        old = sum(1 for h in good if h.startswith('proofs::'))
        print(f'{old} of {sum(1 for h in every if h.startswith("proofs::"))} rows and {len(good) - old} of '
              f'{sum(1 for h in every if h.startswith("tests/"))} tests passed on the sources as they stand')
        if args == ['--check'] and len(good) != len(every):
            sys.exit(1)
        return
    if args not in ([], ['--record']):
        sys.exit(__doc__)
    before = fingerprints(every)
    ran = {build: run(build) for build in BUILDS}
    results = {build: of for build, (of, _) in ran.items()}
    ranges = [said for _, said in ran.values()]
    if any(said != ranges[0] for said in ranges):
        sys.exit('the builds played different ranges: ' + ' '.join(sorted(
            h for h in set().union(*ranges) if len({said.get(h) for said in ranges}) > 1)))
    ranges = ranges[0]
    for build, of in results.items():
        ran = {h for h, r in of.items() if (h.startswith((THROUGH, 'tests/'))) and r != 'ignored'}
        if ran != set(every):
            sys.exit(f'{build}: ran {len(ran)} rows and tests and {len(every)} are written: '
                     + ' '.join(sorted(ran ^ set(every))[:10]))
    failed = sorted({h for of in results.values() for h, r in of.items() if r not in ('ok', 'ignored')})
    if args == ['--record']:
        if fingerprints(every) != before:
            sys.exit('the sources changed while they ran: run it again')
        with open(RECORD, 'w') as f:
            f.write(HEAD)
            for h in every:
                passed = [build for build in BUILDS if results[build][h] == 'ok']
                f.write(f'{"PASSED" if len(passed) == len(BUILDS) else "FAILED"}  {h}  on:{before[h]}  {" ".join(passed) or "-"}{" | " + ranges[h] if h in ranges else ""}\n')
    print('\n'.join(failed) or f'all {len(every)} rows and tests passed in every build')
    sys.exit(bool(failed))


if __name__ == '__main__':
    main()
