#!/usr/bin/env python3
"""native-rows.py [--record | --check | --count]: the rows of
`proofs::through_the_stack` run as tests of the engine that ships.

A row is one game with nothing left open: a proof through the game loop
that a solver could only follow, as the test does. So its recorded run is
the test's, on the engine as it is built to be played and not under
`cfg(kani)` (decided with the goal of 2026-12-23, in
`docs/plans/verification-goals.md`; Kani is kept for the proofs that leave
values open). `scripts/kani/native.txt` has a line for each row:

    PASSED  proofs::through_the_stack::NAME  on:FINGERPRINT  dev release

its result, the fingerprint of the sources it ran on
(`scripts/kani-fingerprint.py`), and the builds it passed in: `dev`, with
arithmetic checked for overflow and the engine's debug assertions on, and
`release`, which is what is played. A line counts for the code as it stands
only while the fingerprint is that of the code; and a row counts as passed
only if it passed in both.

With no argument, runs every row in both builds and says what failed.
With --record, writes the file too: what the run printed, whatever it
printed. A row that is not run is left out, so that a change to the engine
makes every line old and the whole set is run again. With --check, exits 1
if a row has no passing line of the sources as they stand. With --count,
prints how many have, of how many.

`CARGO_TARGET_DIR` is the cargo's own; the builds take the time of a build,
the rows seconds.
"""
import importlib.util, os, re, subprocess, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
RECORD = f'{ROOT}/scripts/kani/native.txt'
THROUGH = 'proofs::through_the_stack::'
BUILDS = {'dev': [], 'release': ['--release']}
HEAD = ('# Each row of proofs::through_the_stack run as a test of the engine as it ships\n'
        '# (scripts/native-rows.py --record): its result, the fingerprint of the sources\n'
        '# it ran on (scripts/kani-fingerprint.py), and the builds it passed in.\n')


def load(name):
    spec = importlib.util.spec_from_file_location(name.replace('-', '_'), f'{ROOT}/scripts/{name}.py')
    module = importlib.util.module_from_spec(spec)
    saved, sys.argv = sys.argv, [f'{name}.py']
    spec.loader.exec_module(module)
    sys.argv = saved
    return module


def rows():
    return [h for h in load('kani-bounded').list_harnesses(f'{ROOT}/mtg-engine/src') if h.startswith(THROUGH)]


def fingerprints(of):
    sources = load('kani-fingerprint').Sources()
    return {h: sources.of(h) for h in of}


def run(build):
    """Each row's outcome in `build`, as the test runner printed it."""
    out = subprocess.run(['cargo', 'test', '-p', 'mtg-engine', '--lib', *BUILDS[build], '--', THROUGH],
                         cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    results = {m.group(1): m.group(2) for m in re.finditer(r'(?m)^test (proofs::through_the_stack::\S+) \.\.\. (\w+)', out.stdout)}
    if 'could not compile' in out.stdout or not results:
        sys.exit(f'{build}: did not build or ran nothing (exit {out.returncode}):\n{out.stdout[-3000:]}')
    print(f'{build}: {sum(1 for r in results.values() if r == "ok")} of {len(results)} passed; exit {out.returncode}; '
          + ' '.join(re.findall(r'(?m)^test result: .*$', out.stdout)))
    failed = [h for h, r in results.items() if r != 'ok']
    # A run that ended badly for another reason than a row's failing is none.
    if bool(failed) != bool(out.returncode):
        sys.exit(f'{build}: exit {out.returncode} and {len(failed)} rows failed')
    return results


def recorded():
    """What the file has: each row's fingerprint, if it passed in every build."""
    found = {}
    if os.path.exists(RECORD):
        for line in open(RECORD):
            p = line.split()
            if len(p) > 2 and not line.startswith('#'):
                found[p[1]] = (p[0] == 'PASSED' and set(p[3:]) >= set(BUILDS), p[2].removeprefix('on:'))
    return found


def current(of=None):
    """The rows whose recorded run is of the sources as they stand: whether
    each passed."""
    was = recorded()
    now = fingerprints(h for h in (of or rows()) if h in was)
    return {h: was[h][0] for h, on in now.items() if was[h][1] == on}


def main():
    args = sys.argv[1:]
    if args in (['--check'], ['--count']):
        every = rows()
        good = {h for h, passed in current(every).items() if passed}
        print(f'{len(good)} of {len(every)} rows passed on the sources as they stand')
        if args == ['--check'] and len(good) != len(every):
            sys.exit(1)
        return
    if args not in ([], ['--record']):
        sys.exit(__doc__)
    every = rows()
    before = fingerprints(every)
    results = {build: run(build) for build in BUILDS}
    for build, of in results.items():
        if set(of) != set(every):
            sys.exit(f'{build}: ran {len(of)} rows and {len(every)} are written: '
                     + ' '.join(sorted(set(of) ^ set(every))[:10]))
    failed = sorted({h for of in results.values() for h, r in of.items() if r != 'ok'})
    if args == ['--record']:
        if fingerprints(every) != before:
            sys.exit('the sources changed while the rows ran: run it again')
        with open(RECORD, 'w') as f:
            f.write(HEAD)
            for h in every:
                passed = [build for build in BUILDS if results[build][h] == 'ok']
                f.write(f'{"PASSED" if len(passed) == len(BUILDS) else "FAILED"}  {h}  on:{before[h]}  {" ".join(passed) or "-"}\n')
    print('\n'.join(failed) or f'all {len(every)} rows passed in every build')
    sys.exit(bool(failed))


if __name__ == '__main__':
    main()
