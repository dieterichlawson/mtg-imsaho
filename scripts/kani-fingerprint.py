#!/usr/bin/env python3
"""kani-fingerprint.py [--files] [HARNESS...]: what a proof's result is a
result of.

A proof is of the code it ran on, and that code goes on being written. A
result recorded for a harness (`scripts/kani/times.txt`) therefore carries
a fingerprint of the sources the harness was built from, written beside
it by the run itself (`scripts/kani-bounded.py` computes it from the crate
it builds, as it builds). A result counts for the code as it stands only
while the fingerprint of that code is the one recorded: `current()` says
which do, and the ledgers that count what is proved count those and no
others (`scripts/kani-claims.py`, `results`).

The fingerprint of a harness is a hash of:

- every source of the engine and of the kernel under it that is no part of
  the proofs (`mtg-engine/src`, `mtg-kernel/src`, without
  `mtg-engine/src/proofs`), the crates' manifests and the lock file. A
  change to any line of the engine or to any card is a change to every
  proof's fingerprint: which proofs a line of the engine reaches is not
  something a script can say, and saying too many is the safe side.
- the proof sources the harness is built from: the file it is written in,
  the files of the modules that one is inside (`use super::*`, and the
  macros that write the rows), and, from each of those, the file of every
  other module of the proofs that a path in it names or a `use` line
  brings in, and so on until nothing is added. A path counts wherever it
  stands, in a comment as much as in the code, and a bare first name
  (`cards::board`) counts as a module of the proofs wherever one of that
  name is in reach, whether or not it is that one the path means: saying
  too many is the safe side here too. A `mod` line alone names nothing: a
  file that only declares a module takes nothing from it.

What this cannot say: that a harness reaches nothing else. A module of the
proofs brought in under another name (`use ... as`) and used by that name
alone is found at the `use`; one reached only through a macro written in
a file outside all of this would be missed, and there is none. And it is
of the sources alone: the toolchain (Kani, CBMC) and the driver's flags
are not in it, and a change to those is a reason to run everything again
that no fingerprint here gives.

With no argument, prints how many harnesses there are and how many
different fingerprints. With names, prints each harness's fingerprint, or
with --files the sources it is of, the engine's apart.
"""
import glob, hashlib, importlib.util, os, re, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PROOFS = 'mtg-engine/src/proofs'


def read(path):
    with open(path, 'rb') as f:
        return f.read()


PATH = re.compile(r'\b[A-Za-z_]\w*(?:::[A-Za-z_]\w*)+')
USE = re.compile(r'\buse\s+([^;]+);')


class Sources:
    """The sources under `base` (a checkout, or a copy of its crates) and
    the fingerprints they give."""

    def __init__(self, base=ROOT):
        self.base = base
        rs = [os.path.relpath(f, base) for crate in ('mtg-engine', 'mtg-kernel')
              for f in glob.glob(f'{base}/{crate}/src/**/*.rs', recursive=True)]
        self.proofs = {f: self.module_of(f) for f in rs if f.startswith(PROOFS + '/') or f == PROOFS + '.rs'}
        other = [f for f in ('Cargo.toml', 'Cargo.lock', 'mtg-engine/Cargo.toml', 'mtg-kernel/Cargo.toml')
                 if os.path.exists(f'{base}/{f}')]
        self.hashes = {}
        self.engine = self.digest([f for f in rs if f not in self.proofs] + other)
        self.by_module = {m: f for f, m in self.proofs.items()}
        self.named, self.reached, self.prints = {}, {}, {}

    def digest(self, files):
        h = hashlib.sha256()
        for rel in sorted(files):
            if rel not in self.hashes:
                self.hashes[rel] = hashlib.sha256(read(f'{self.base}/{rel}')).hexdigest()
            h.update(f'{rel} {self.hashes[rel]}\n'.encode())
        return h.hexdigest()

    @staticmethod
    def module_of(rel):
        """`proofs::cards::auras` for `.../proofs/cards/auras.rs`, and
        `proofs::cards` for `.../proofs/cards/mod.rs` or `.../proofs/cards.rs`."""
        m = rel[len('mtg-engine/src/'):-len('.rs')]
        if m.endswith('/mod'):
            m = m[:-len('/mod')]
        return tuple(m.split('/'))

    def longest(self, path):
        """The module of the proofs that the longest beginning of `path`
        names, or None."""
        for i in range(len(path), 0, -1):
            if path[:i] in self.by_module:
                return path[:i]
        return None

    def meant(self, module, segments, globbed):
        """The modules of the proofs a path written in `module`'s file may
        name. `crate::proofs::...` names one from the top; `super::` and
        `self::` name one from the module or from one it is inside (a path
        in a module written inside the file is one `super` nearer than it
        looks, so both are taken); and a bare first name is taken as a
        module wherever one of that name is in reach: under the module,
        under any it is inside, or under one whose every name was brought
        in (`use x::*`)."""
        if segments[0] == 'crate':
            return {self.longest(segments[1:])} if segments[1:2] == ('proofs',) else set()
        if segments[0] in ('super', 'self'):
            k = 0
            while k < len(segments) and segments[k] == 'super':
                k += 1
            rest = segments[k + (segments[k:k + 1] == ('self',)):]
            return {self.longest(module[:len(module) - j] + rest) for j in range(k + 1) if j <= len(module)}
        bases = [module[:i] for i in range(1, len(module) + 1)] + sorted(globbed)
        return {self.longest(b + segments) for b in bases if b + segments[:1] in self.by_module}

    def names(self, rel):
        """The files of the modules of the proofs that the file `rel`
        names, by any path in it and by what its `use` lines bring in."""
        if rel in self.named:
            return self.named[rel]
        module = self.proofs[rel]
        text = read(f'{self.base}/{rel}').decode(errors='replace')
        found, globbed = set(), set()
        # What `use` brings in first: a later bare path may be through it.
        for use in USE.findall(text):
            first = PATH.match(use.strip()) or re.match(r'[A-Za-z_]\w*', use.strip())
            if not first:
                continue
            for m in self.meant(module, tuple(first.group(0).split('::')), globbed):
                if m is None:
                    continue
                found.add(m)
                words = set(re.findall(r'[A-Za-z_]\w*', use))
                under = [n for n in self.by_module if n[:len(m)] == m and all(part in words for part in n[len(m):])]
                found.update(under)
                if '*' in use:
                    globbed.update(under)
        for path in PATH.findall(text):
            found.update(m for m in self.meant(module, tuple(path.split('::')), globbed) if m is not None)
        self.named[rel] = {self.by_module[m] for m in found}
        return self.named[rel]

    def within(self, module):
        """The files of the modules `module` is inside, and its own."""
        return {self.by_module[module[:i]] for i in range(1, len(module) + 1) if module[:i] in self.by_module}

    def files(self, rel):
        """Every proof source the file `rel` is built from."""
        if rel in self.reached:
            return self.reached[rel]
        found, todo = set(), [rel]
        while todo:
            f = todo.pop()
            if f in found:
                continue
            found.add(f)
            todo.extend((self.names(f) | self.within(self.proofs[f])) - found)
        self.reached[rel] = found
        return found

    def file_of(self, harness):
        """The file a harness is written in: that of the longest part of
        its path that is a module with a file."""
        module = self.longest(tuple(harness.split('::'))[:-1])
        return self.by_module[module] if module else None

    def of(self, harness):
        """The harness's fingerprint: twelve hex digits, or `-` for a name
        that is in no module of the proofs."""
        rel = self.file_of(harness)
        if rel is None:
            return '-'
        if rel not in self.prints:
            self.prints[rel] = hashlib.sha256((self.engine + self.digest(self.files(rel))).encode()).hexdigest()[:12]
        return self.prints[rel]


def recorded(path=f'{ROOT}/scripts/kani/times.txt'):
    """The fingerprint recorded beside each harness's last result (`-`
    for a result recorded before there were fingerprints)."""
    on = {}
    for line in open(path, errors='replace'):
        p = line.split()
        if len(p) > 2 and not line.startswith('#'):
            on[p[2]] = p[3][len('on:'):] if len(p) > 3 and p[3].startswith('on:') else '-'
    return on


def current(base=ROOT):
    """The harnesses whose recorded result is of the sources as they
    stand."""
    sources = Sources(base)
    return {h for h, was in recorded().items() if was != '-' and was == sources.of(h)}


def main():
    args = [a for a in sys.argv[1:] if a != '--files']
    sources = Sources()
    if not args:
        spec = importlib.util.spec_from_file_location('kb', f'{ROOT}/scripts/kani-bounded.py')
        kb = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(kb)
        every = kb.list_harnesses(f'{ROOT}/mtg-engine/src')
        prints = {sources.of(h) for h in every}
        now = current()
        print(f'{len(every)} harnesses, {len(prints)} fingerprints; {len(now)} recorded results are of the sources as they stand')
        return
    for h in args:
        if '--files' in sys.argv:
            print(h)
            for f in sorted(sources.files(sources.file_of(h)) if sources.file_of(h) else []):
                print('   ', f)
        else:
            print(sources.of(h), h)


if __name__ == '__main__':
    main()
