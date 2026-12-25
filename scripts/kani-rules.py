#!/usr/bin/env python3
"""kani-rules.py: every rule of the Comprehensive Rules in force, whether
it can matter to a game of the pool's cards, and the proofs that play it.

`scripts/kani/rules.tsv` has a row for each numbered rule of the edition
its first line names (`601.2`, `601.2a`), in the order of the rules:

1. the rule's number;
2. its first words, to find it by (the text is Wizards of the Coast's, and
   is not copied here: the first line says where it is, and the sum of the
   file it was read from);
3. whether it can matter to a two-player game played with the pool's 270
   cards through this engine: `yes`, `no`, or `-` while nobody has read it
   for that;
4. the proofs that play it, `; ` between them;
5. those of them, or others, that play it over a range and not one game:
   the values left open to the prover, or every combination played and
   counted;
6. why it cannot matter; or how it comes up, and what is asked of the
   engine. `DEVIATES:` begins what the engine is known to do otherwise.

A rule that only names a section, defines a word no other rule needs
here, or is of a card, a format or a table this game does not have cannot
matter, and says so. When in doubt it matters.

A proof is named by a regular expression that a whole name must match:

- `proofs::...`, a harness of `mtg-engine/src/proofs` (the rows of
  `proofs::through_the_stack` are also tests of the shipped build);
- `tests/FILE::NAME`, a test of `mtg-engine/tests/FILE.rs`;
- `kernel/FILE::NAME`, a function of `mtg-kernel/src/FILE.rs` that Verus
  proves for every value.

    kani-rules.py                 write the ledger again: its rows as they
                                  are, whole sections that cannot matter
                                  (NOT_HERE) filled in
    kani-rules.py --edition FILE URL
                                  begin again from the text of an edition:
                                  the rows of the rules it keeps are kept
                                  where the rule's words are the same, and
                                  are `-` again where they are not
    kani-rules.py --merge PART    take rows (rule, matters, proofs, ranges,
                                  note, tab-separated) from a file
    kani-rules.py --check         exit 1 if a row is badly formed or names
                                  a proof that is not there
    kani-rules.py --count         print the numbers
    kani-rules.py --kernel LOG    write `scripts/kani/kernel.txt`: what Verus
                                  printed (`prove.sh verus 2>&1 | tee LOG`)
"""
import glob, hashlib, importlib.util, os, re, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LEDGER = f'{ROOT}/scripts/kani/rules.tsv'
RULE = re.compile(r'^(\d{3}\.\d+)([a-z]?)\.? (.*)')

# Sections that cannot matter, whole, and why.
NO_KEYWORD = 'no card of the pool has or gives it'
KEYWORDS = {1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 15, 16, 17, 19, 20, 34}
ACTIONS = {1, 2, 3, 5, 6, 7, 8, 9, 10, 12, 13, 14, 17, 18, 19, 20, 21, 23, 24, 26, 27}
NOT_HERE = {
    '123': 'stickers: no card of the pool makes one',
    '309': 'dungeons: none in the pool', '310': 'battles: none in the pool',
    '311': 'planes: Planechase', '312': 'phenomena: Planechase', '313': 'vanguards: a variant',
    '314': 'schemes: Archenemy', '315': 'conspiracies: a draft variant',
    '407': 'ante: not played for',
    '706': 'no card of the pool rolls a die',
    '708': 'no card of the pool is or turns anything face down',
    '709': 'no split card in the pool', '710': 'no flip card in the pool',
    '711': 'no leveler card in the pool', '713': 'no meld card in the pool',
    '715': 'no Saga in the pool', '716': 'no adventurer card in the pool',
    '717': 'no Class in the pool', '718': 'no Attraction in the pool',
    '719': 'no prototype card in the pool', '720': 'no Case in the pool',
    '721': 'no Omen card in the pool', '722': 'no station card in the pool',
    '723': 'no preparation card in the pool',
    '726': 'nothing in the pool makes a monarch', '727': 'nothing in the pool gives the initiative',
    '729': 'nothing in the pool gives rad counters', '730': 'nothing in the pool starts a subgame',
    '731': 'nothing in the pool merges', '732': 'nothing in the pool makes it day or night',
}
for section in list(range(801, 812)):
    NOT_HERE[str(section)] = 'a multiplayer option or variant: the game is of two players'
for section in range(901, 906):
    NOT_HERE[str(section)] = 'a casual variant this engine does not play'


def load(name):
    spec = importlib.util.spec_from_file_location(name.replace('-', '_'), f'{ROOT}/scripts/{name}.py')
    module = importlib.util.module_from_spec(spec)
    saved, sys.argv = sys.argv, [f'{name}.py']
    spec.loader.exec_module(module)
    sys.argv = saved
    return module


def edition(path):
    """The numbered rules of an edition's text, in order: number and text."""
    rules, seen = [], set()
    for line in open(path, encoding='utf-8-sig'):
        m = RULE.match(line.strip())
        if m and m.group(1) + m.group(2) not in seen:
            seen.add(m.group(1) + m.group(2))
            rules.append((m.group(1) + m.group(2), ' '.join(m.group(3).split())))
    return rules


def words(text):
    """A rule's first words: enough to find it by."""
    return ' '.join(text.split()[:8])


def absent(rule):
    """Why `rule` cannot matter, if its whole section cannot."""
    section, number = re.match(r'(\d+)\.(\d+)', rule).groups()
    if section == '702' and int(number) not in KEYWORDS or section == '701' and int(number) not in ACTIONS:
        return NO_KEYWORD
    return NOT_HERE.get(section)


def read():
    head, rows = '', []
    if os.path.exists(LEDGER):
        for line in open(LEDGER):
            if line.startswith('#'):
                head += line
            else:
                rows.append(line.rstrip('\n').split('\t'))
    return head, rows


def write(head, rows):
    out = []
    for rule, first, matters, proofs, ranges, note in rows:
        why = absent(rule)
        if why and matters == '-':
            matters, note = 'no', why
        out.append('\t'.join((rule, first, matters, proofs, ranges, note)))
    with open(LEDGER, 'w') as f:
        f.write(head + '\n'.join(out) + '\n')


def from_edition(path, url):
    text = open(path, 'rb').read()
    when = re.search(r'effective as of ([A-Z][a-z]+ \d+, \d+)', text.decode('utf-8-sig')).group(1)
    rules = edition(path)
    head = (f'# The Comprehensive Rules effective {when}: {len(rules)} rules, from {url} (as UTF-8, sha256 {hashlib.sha256(text).hexdigest()}).\n'
            '# Written by scripts/kani-rules.py, which says what each column is; all but the first two are kept.\n'
            '# rule\tfirst words\tmatters\tproofs\tranges\tnote\n')
    had = {r[0]: r for r in read()[1]}
    write(head, [had[rule] if rule in had and had[rule][1] == words(text) else [rule, words(text), '-', '-', '-', '-']
                 for rule, text in rules])


def merge(path):
    head, rows = read()
    at = {r[0]: r for r in rows}
    n = 0
    for line in open(path):
        if line.startswith('#') or not line.strip():
            continue
        rule, matters, proofs, ranges, note = line.rstrip('\n').split('\t')
        if rule not in at:
            sys.exit(f'{path}: no rule {rule}')
        at[rule][2:] = [matters, proofs or '-', ranges or '-', note or '-']
        n += 1
    write(head, rows)
    print(f'{n} rows of {path}')


def names():
    """Every proof a row may name."""
    found = {'proofs': load('kani-bounded').list_harnesses(f'{ROOT}/mtg-engine/src'), 'tests': [], 'kernel': []}
    for f in glob.glob(f'{ROOT}/mtg-engine/tests/*.rs'):
        for m in re.finditer(r'#\[test\]\s*(?:#\[[^\]]*\]\s*|//[^\n]*\n\s*)*fn (\w+)', open(f).read()):
            found['tests'].append(f'tests/{os.path.basename(f)[:-3]}::{m.group(1)}')
    for f in glob.glob(f'{ROOT}/mtg-kernel/src/*.rs'):
        for m in re.finditer(r'\bfn (\w+)', open(f).read()):
            found['kernel'].append(f'kernel/{os.path.basename(f)[:-3]}::{m.group(1)}')
    return found


def of(cell):
    return [] if cell == '-' else [p.strip() for p in cell.split(';') if p.strip()]


def matching(pattern, known):
    return [n for n in known.get(re.match(r'\w+', pattern).group(0), []) if re.fullmatch(pattern, n)]


def check(rows):
    known, bad, seen = names(), [], {}
    for rule, _, matters, proofs, ranges, note in rows:
        if matters not in ('yes', 'no', '-'):
            bad.append(f'{rule}: matters is {matters!r}')
        if matters == 'no' and note == '-':
            bad.append(f'{rule}: cannot matter, and does not say why')
        if matters != 'yes' and (proofs != '-' or ranges != '-'):
            bad.append(f'{rule}: names proofs and is not said to matter')
        for pattern in of(proofs) + of(ranges):
            if pattern not in seen:
                try:
                    seen[pattern] = bool(matching(pattern, known))
                except (re.error, AttributeError) as e:
                    seen[pattern] = False
                    bad.append(f'{rule}: {pattern!r}: {e}')
            if not seen[pattern]:
                bad.append(f'{rule}: no proof is named {pattern}')
    return bad


def kernel_sources():
    h = hashlib.sha256()
    for f in sorted(glob.glob(f'{ROOT}/mtg-kernel/src/**/*.rs', recursive=True)) + [f'{ROOT}/mtg-kernel/Cargo.toml']:
        h.update(open(f, 'rb').read())
    return h.hexdigest()


def kernel_passed():
    """Whether Verus's recorded run is of the kernel as it stands, and
    verified all of it (`kani-rules.py --kernel` writes the record from its output)."""
    path = f'{ROOT}/scripts/kani/kernel.txt'
    said = open(path).read() if os.path.exists(path) else ''
    results = re.findall(r'\b(\d+) verified, (\d+) errors', said)
    return f'on:{kernel_sources()}' in said and bool(results) and all(n != '0' and errors == '0' for n, errors in results)


class Proofs:
    """What the ledgers name, and which of it passed on the sources as they
    stand: a harness by its recorded result (`kani-claims.py`, `results`),
    a test by its recorded run (`native-rows.py`), a function of the kernel
    by Verus's recorded run of it (`scripts/kani/kernel.txt`)."""

    def __init__(self, last=None):
        self.known = names()
        self.last = last if last is not None else load('kani-claims').results()
        native = load('native-rows')
        self.tests = native.current(self.known['tests'])
        self.kernel = kernel_passed()
        self.seen = {}

    def named(self, pattern):
        if pattern not in self.seen:
            self.seen[pattern] = matching(pattern, self.known)
        return self.seen[pattern]

    def passed(self, pattern):
        """Everything the pattern names passed, and it names something."""
        every = self.named(pattern)
        return bool(every) and all(self.last.get(n) == 'SUCCESSFUL' if n.startswith('proofs::') else self.tests.get(n, False)
                                   if n.startswith('tests/') else self.kernel for n in every)


def numbers(rows=None, proofs=None):
    """The rules; those read; those that matter; of those the ones a proof
    is named for and the ones every such proof of passed, the same of
    ranges, and the known deviations."""
    rows, proofs = rows or read()[1], proofs or Proofs()
    yes = [r for r in rows if r[2] == 'yes']
    named = [r for r in yes if of(r[3]) or of(r[4])]
    ranged = [r for r in yes if of(r[4])]
    return {'rules': len(rows), 'read': sum(1 for r in rows if r[2] != '-'), 'matter': len(yes),
            'named': len(named), 'proved': sum(1 for r in named if all(map(proofs.passed, of(r[3]) + of(r[4])))),
            'ranged': len(ranged), 'ranges_proved': sum(1 for r in ranged if all(map(proofs.passed, of(r[4])))),
            'deviate': sum(1 for r in yes if r[5].startswith('DEVIATES:'))}


def main():
    args = sys.argv[1:]
    if not args:
        write(*read())
    elif args[0] == '--edition' and len(args) == 3:
        from_edition(args[1], args[2])
    elif args[0] == '--merge' and len(args) == 2:
        merge(args[1])
    elif args == ['--check']:
        head, rows = read()
        bad = check(rows)
        if bad:
            sys.exit('\n'.join(bad[:60]) + (f'\n... {len(bad)} in all' if len(bad) > 60 else ''))
        print(f'{len(rows)} rules, every proof named is there')
    elif args == ['--count']:
        print(numbers())
    elif args[0] == '--kernel' and len(args) == 2:
        said = re.findall(r'verification results:: .*', open(args[1]).read())
        with open(f'{ROOT}/scripts/kani/kernel.txt', 'w') as f:
            f.write('# What Verus printed of mtg-kernel (scripts/prove.sh verus), and the sources it was of.\n'
                    f'on:{kernel_sources()}\n' + '\n'.join(said) + '\n')
    else:
        sys.exit(__doc__)


if __name__ == '__main__':
    main()
