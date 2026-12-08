#!/usr/bin/env python3
"""scripts/kani-tiers.py: the harness lists the Kani tiers in CI run.

    kani-tiers.py write RESULTS [--budget SECONDS]
        From RESULTS (a results file of a run of every harness, as
        kani-bounded.py writes it), write scripts/kani/:
          times.txt          each harness's last result and seconds, which
                             --shard shares the scheduled run out by, and
                             the fingerprint of the sources that result is
                             of, where the run wrote one (`on:`,
                             scripts/kani-fingerprint.py);
          expected-open.txt  the harnesses whose last result is not
                             SUCCESSFUL, which the tiers do not fail on;
          pr.list            the harnesses a pull request runs: the
                             fastest proved harness of each module of the
                             proofs, fastest first, while their seconds sum
                             to under BUDGET (default 600).
    kani-tiers.py record RESULTS... [--budget SECONDS]
        The same from what is recorded already (times.txt) with the
        results of a run of some of the harnesses laid over it: each
        harness's result in the last file that has one, and NOT_RUN for a
        harness written since that no file has a result for. Such a
        harness is expected open, and the scheduled run leaves it out
        (`kani-bounded.py --skip-not-run`) until it has a result.
    kani-tiers.py pr [--base REF] [--extra SECONDS]
        The harnesses a pull request runs, printed: pr.list, and for each
        proof module the change edits (git diff REF...HEAD, default
        origin/master), its own proved harnesses, fastest first, while they
        sum to under EXTRA seconds (default 600) more.

The scheduled run of every harness (`.github/workflows/proofs-full.yml`)
is what refreshes these: its merged results are the RESULTS to write
from. `docs/plans/formal-verification.md`, "Running the proofs", says what
each tier is for.
"""
import argparse, importlib.util, os, re, subprocess, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DIR = os.path.join(ROOT, 'scripts', 'kani')


def last_results(path, on=None):
    """Each harness's last result and the seconds of every attempt summed;
    and into `on`, the fingerprint of the sources that result is of, where
    its line has one (`on:...`, scripts/kani-fingerprint.py)."""
    last, took = {}, {}
    with open(path, errors='replace') as f:
        for l in f:
            p = l.split()
            if len(p) < 3:
                continue
            last[p[2]] = p[0]
            m = re.match(r'(\d+)s$', p[1])
            took[p[2]] = took.get(p[2], 0) + (int(m.group(1)) if m else 0)
            if on is not None:
                on[p[2]] = p[3] if len(p) > 3 and p[3].startswith('on:') and p[3] != 'on:-' else ''
    return last, took


def harnesses():
    spec = importlib.util.spec_from_file_location('kb', os.path.join(ROOT, 'scripts', 'kani-bounded.py'))
    kb = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(kb)
    return kb.list_harnesses(os.path.join(ROOT, 'mtg-engine', 'src'))


def module(h):
    return h.rsplit('::', 1)[0]


def write(results, budget):
    on = {}
    last, took = last_results(results, on)
    every = harnesses()
    missing = [h for h in every if h not in last]
    if missing:
        sys.exit(f'{len(missing)} harnesses have no result in {results}, the first {missing[0]}')
    os.makedirs(DIR, exist_ok=True)
    with open(os.path.join(DIR, 'times.txt'), 'w') as f:
        f.write('# Each harness\'s last result and its seconds, every attempt summed, from the\n'
                '# last run of every harness (scripts/kani-tiers.py write). --shard reads it.\n'
                '# After a name, `on:` and the fingerprint of the sources the result is of\n'
                '# (scripts/kani-fingerprint.py); a result with none is of sources unknown.\n')
        for h in every:
            f.write(f'{last[h]:10s} {took[h]:>7d}s  {h}{"  " + on[h] if on.get(h) else ""}\n')
    open_ = [h for h in every if last[h] != 'SUCCESSFUL']
    with open(os.path.join(DIR, 'expected-open.txt'), 'w') as f:
        f.write('# The harnesses known not to prove, each with its last result in the last\n'
                '# run of every harness (scripts/kani-tiers.py write). The tiers in CI fail\n'
                '# on any other harness that does not prove; one of these that proves is\n'
                '# said so, to be taken off.\n')
        for h in open_:
            f.write(f'{h}  # {last[h]}\n')
    fastest = {}
    for h in every:
        if last[h] == 'SUCCESSFUL' and (module(h) not in fastest or took[h] < took[fastest[module(h)]]):
            fastest[module(h)] = h
    chosen, total = [], 0
    for h in sorted(fastest.values(), key=lambda h: (took[h], h)):
        if total + took[h] > budget:
            break
        chosen.append(h)
        total += took[h]
    with open(os.path.join(DIR, 'pr.list'), 'w') as f:
        f.write(f'# What a pull request proves: the fastest proved harness of each module of\n'
                f'# the proofs, fastest first, {len(chosen)} of the {len(fastest)} modules within {budget} s\n'
                f'# ({total} s in the last run). Written by scripts/kani-tiers.py write.\n')
        for h in chosen:
            f.write(h + '\n')
    print(f'{len(every)} harnesses: {len(open_)} expected open; pr.list {len(chosen)} of {len(fastest)} modules, {total} s')


def pr(base, extra):
    names = [n for n in (l.split('#', 1)[0].strip() for l in open(os.path.join(DIR, 'pr.list'))) if n]
    last, took = last_results(os.path.join(DIR, 'times.txt'))
    changed = subprocess.run(['git', 'diff', '--name-only', f'{base}...HEAD'], cwd=ROOT,
                             capture_output=True, text=True, check=True).stdout.split()
    prefix = 'mtg-engine/src/'
    modules = set()
    for path in changed:
        if path.startswith(prefix + 'proofs/') and path.endswith('.rs'):
            m = path[len(prefix):-len('.rs')]
            modules.add(m[:-len('/mod')] if m.endswith('/mod') else m)
    modules = {m.replace('/', '::') for m in modules}
    total = 0
    for h in sorted((h for h in harnesses() if any(h.startswith(m + '::') for m in modules) and h not in names),
                    key=lambda h: (took.get(h, 120), h)):
        if last.get(h, 'SUCCESSFUL') != 'SUCCESSFUL':
            continue
        if total + took.get(h, 120) > extra:
            break
        names.append(h)
        total += took.get(h, 120)
    print('\n'.join(names))


def record(results, budget):
    """What is recorded, with the results of a run of some of the harnesses
    laid over it: a harness's last result in the last file that has one,
    and NOT_RUN for a harness no file has a result for."""
    lines = {}
    for path in [os.path.join(DIR, 'times.txt')] + results:
        with open(path, errors='replace') as f:
            for l in f:
                p = l.split()
                if len(p) > 2 and not l.startswith('#') and not (p[0] == 'NOT_RUN' and 'codegen failed' in l):
                    lines.setdefault(p[2], {})[path] = lines.get(p[2], {}).get(path, []) + [l.rstrip('\n')]
    merged = os.path.join(ROOT, 'logs', 'kani', 'recorded.txt')
    os.makedirs(os.path.dirname(merged), exist_ok=True)
    every = harnesses()
    with open(merged, 'w') as f:
        for h in every:
            if h in lines:
                # The attempts of the last file that ran it: its seconds are theirs.
                f.write('\n'.join(lines[h][list(lines[h])[-1]]) + '\n')
            else:
                f.write(f"{'NOT_RUN':10s} {'0s':>8s}  {h}  written, not yet run\n")
    write(merged, budget)
    os.remove(merged)


def main():
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest='what', required=True)
    w = sub.add_parser('write')
    w.add_argument('results')
    w.add_argument('--budget', type=int, default=600)
    r = sub.add_parser('record')
    r.add_argument('results', nargs='+')
    r.add_argument('--budget', type=int, default=600)
    p = sub.add_parser('pr')
    p.add_argument('--base', default='origin/master')
    p.add_argument('--extra', type=int, default=600)
    a = ap.parse_args()
    if a.what == 'write':
        write(a.results, a.budget)
    elif a.what == 'record':
        record(a.results, a.budget)
    else:
        pr(a.base, a.extra)


if __name__ == '__main__':
    main()
