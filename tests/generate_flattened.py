"""The programs of generate_program.py with the order of their statements
hidden, in the ways JavaScript obfuscators do it."""
import runpy, sys
from pathlib import Path

Base = runpy.run_path(str(Path(__file__).with_name('generate_program.py')))['G']

class G(Base):
    def __init__(self, seed):
        super().__init__(seed)
        self.count = 0

    def block(self, d, n=None):
        n = n if n is not None else self.r.randrange(1, 4)
        # (`break` would have another meaning)
        if self.loops or self.labels or d > 3 or n == 0 or self.r.random() < .3:
            return super().block(d, n)
        self.count += 1
        form = self.ch('list', 'switch', 'switch', 'if')
        return self.in_list(d, n) if form == 'list' else self.by_number(d, n, form)

    def loop(self):
        return self.ch('while (true)', 'while (!![])', 'for (;;)')

    def in_list(self, d, n):
        order, index = 'q%d' % self.count, 'n%d' % self.count
        names = [str(k) for k in range(n + 1)]
        self.r.shuffle(names)
        cases = ["case '%s': {\n%s\n} continue;" % (name, self.stmt(d)) for name in names[:-1]]
        cases.append("case '%s': {\nout.push(%d);\n} continue;" % (names[-1], n))
        self.r.shuffle(cases)
        split = self.ch("'%s'.split('|')", "'%s'['split']('|')") % '|'.join(names)
        if self.r.random() < .4:
            return self.by_item(split, order, index, cases)
        return '%s %s = %s, %s = 0;\n%s {\nswitch (%s[%s++]) {\n%s\n}\nbreak;\n}' % (
            self.ch('var', 'let'),
            order, split, index, self.loop(), order, index, '\n'.join(cases))

    def by_item(self, split, order, index, cases):
        """The item in a variable, compared by `if` or `switch`."""
        item = 'i%d' % self.count
        head = '%s %s = %s, %s = 0;\n%s {\n%s %s = %s[%s++];\n' % (
            self.ch('var', 'let'), order, split, index, self.loop(), self.ch('var', 'let', 'const'), item, order, index)
        if self.r.random() < .3:
            return head + 'switch (%s) {\n%s\n}\nbreak;\n}' % (item, '\n'.join(cases))
        tests = [c.replace('case ', 'if (%s === ' % item, 1).replace(':', ')', 1).removesuffix(' continue;') for c in cases]
        return head + '%s else break;\n}' % ' else '.join(tests)

    def by_number(self, d, n, form):
        state = 's%d' % self.count
        numbers = iter(self.r.sample(range(70000, 9999999), 4 * n + 8))
        steps = []
        def go(to):
            return '%s = %d;' % (state, to)
        at = start = next(numbers)
        for _ in range(n):
            after = next(numbers)
            if self.r.random() < .3:
                yes, no = next(numbers), next(numbers)
                test = self.expr()
                steps.append((at, self.ch('%s = %s ? %d : %d;' % (state, test, yes, no),
                                          'if (%s) %s else %s' % (test, go(yes), go(no)))))
                steps.append((yes, self.stmt(d) + '\n' + go(after)))
                steps.append((no, self.stmt(d) + '\n' + go(after)))
            else:
                steps.append((at, self.stmt(d) + '\n' + go(after)))
            at = after
        end = at
        # never reached
        for _ in range(max(1, 4 - len(steps))):
            steps.append((next(numbers), 'out.push("never");\n' + go(start)))
        self.r.shuffle(steps)
        head = '%s %s = %d;\n' % (self.ch('var', 'let'), state, start)
        if form == 'switch':
            cases = ['case %d: {\n%s\nbreak;\n}' % s for s in steps]
            return head + 'while (%s !== %d) {\nswitch (%s) {\n%s\n}\n}' % (state, end, state, '\n'.join(cases))
        tests = ['if (%s === %d) {\n%s\n}' % (state, number, body) for number, body in steps]
        return head + '%s {\nif (%s === %d) break;\n%s\n}' % (self.loop(), state, end, ' else '.join(tests))

if __name__ == '__main__':
    sys.stdout.write(G(int(sys.argv[1])).program())
