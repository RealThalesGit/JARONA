"""Random JavaScript programs with deterministic output, for round-trip
testing the decompiler: original and decompiled source must print the same."""
import random, sys

class G:
    def __init__(self, seed):
        self.r = random.Random(seed)
        self.vars = ['a', 'b', 'c', 'd']
        self.labels = []
        self.loops = 0
        self.fn = 0
        self.funcs = []
        self.guards = set()

    def ch(self, *xs):
        return self.r.choice(xs)

    def atom(self):
        r = self.r.random()
        if r < .45:
            return self.r.choice(self.vars)
        if r < .75:
            return str(self.r.randrange(-3, 10))
        if r < .82:
            return self.ch('null', 'undefined', 'true', 'false', '"s"', '""')
        if r < .9 and self.funcs:
            return '%s(%s)' % (self.r.choice(self.funcs), self.r.choice(self.vars))
        return self.ch('o.x', 'o.y', 'arr[1]', 'arr.length', '(o.z ?? 4)', 'o?.w?.v')

    def expr(self, d=0):
        if d > 2 or self.r.random() < .3:
            return self.atom()
        k = self.r.randrange(12)
        e = lambda: self.expr(d + 1)
        if k < 4:
            return '(%s %s %s)' % (e(), self.ch('+', '-', '*', '%', '&', '|', '^', '<<', '>>', '>>>'), e())
        if k == 4:
            return '(%s %s %s)' % (e(), self.ch('<', '>', '<=', '>=', '==', '!=', '===', '!=='), e())
        if k == 5:
            return '(%s %s %s)' % (e(), self.ch('&&', '||', '??'), e())
        if k == 6:
            return '(%s ? %s : %s)' % (e(), e(), e())
        if k == 7:
            return '(%s, %s)' % (e(), e())
        if k == 8:
            return '%s(%s)' % (self.ch('!', '-', '~', 'typeof ', '+'), e())
        if k == 9:
            v = self.r.choice(self.vars)
            return self.ch('(%s++)' % v, '(++%s)' % v, '(%s--)' % v, '(--%s)' % v)
        if k == 10:
            v = self.r.choice(self.vars)
            return '(%s %s %s)' % (v, self.ch('=', '+=', '-=', '|=', '&&=', '||=', '??='), e())
        return '[%s, %s].length' % (e(), e())

    def num(self, e):
        return '(%s) | 0' % e

    def block(self, d, n=None):
        n = n if n is not None else self.r.randrange(1, 4)
        return '\n'.join(self.stmt(d) for _ in range(n))

    def stmt(self, d):
        ind = '  ' * d
        if d > 4:
            return ind + 'out.push(%s);' % self.expr()
        k = self.r.randrange(16)
        v = self.r.choice(self.vars)
        if k < 3:
            return ind + 'out.push(%s);' % self.expr()
        if k == 3:
            return ind + '%s = %s;' % (v, self.num(self.expr()))
        if k == 4:
            s = ind + 'if (%s) {\n%s\n%s}' % (self.expr(), self.block(d + 1), ind)
            if self.r.random() < .6:
                if self.r.random() < .4:
                    s += ' else {\n%s\n%s}' % (self.stmt(d), ind)
                else:
                    s += ' else {\n%s\n%s}' % (self.block(d + 1), ind)
            return s
        if k in (5, 6, 7) and self.loops < 3:
            self.loops += 1
            lab = None
            if self.r.random() < .3:
                lab = 'L%d' % self.r.randrange(1000)
                while lab in self.labels:
                    lab += '_'
                self.labels.append(lab)
            g = 'g%d' % self.r.randrange(1000)
            while g in self.guards:
                g += '_'
            self.guards.add(g)
            guard = 'if (++%s > 6) break;' % g
            body = self.block(d + 1)
            pre = ind + 'let %s = 0;\n' % g
            head = (lab + ': ') if lab else ''
            if k == 5:
                s = pre + ind + head + 'while (%s) {\n%s  %s\n%s\n%s}' % (self.expr(), ind, guard, body, ind)
            elif k == 6:
                s = pre + ind + head + 'do {\n%s  %s\n%s\n%s} while (%s);' % (ind, guard, body, ind, self.expr())
            else:
                i = 'i%d' % self.r.randrange(1000)
                s = pre + ind + head + 'for (let %s = 0; %s < %d; %s++) {\n%s  %s\n%s  out.push(%s);\n%s\n%s}' % (
                    i, i, self.r.randrange(1, 4), i, ind, guard, ind, i, body, ind)
            if lab:
                self.labels.pop()
            self.loops -= 1
            return s
        if k == 8 and self.loops:
            if self.labels and self.r.random() < .4:
                return ind + 'if (%s) %s %s;' % (self.expr(), self.ch('break', 'continue'), self.labels[-1])
            return ind + 'if (%s) %s;' % (self.expr(), self.ch('break', 'continue'))
        if k == 9:
            cases = []
            for c in self.r.sample(range(-1, 5), self.r.randrange(1, 4)):
                body = self.block(d + 2, self.r.randrange(0, 3))
                brk = ('\n' + ind + '    break;') if self.r.random() < .6 else ''
                cases.append('%s  case %d:\n%s%s' % (ind, c, body, brk))
            if self.r.random() < .5:
                cases.insert(self.r.randrange(len(cases) + 1), '%s  default:\n%s' % (ind, self.block(d + 2, 1)))
            return ind + 'switch ((%s) | 0) {\n%s\n%s}' % (self.expr(), '\n'.join(cases), ind)
        if k == 10:
            s = ind + 'try {\n%s\n' % self.block(d + 1)
            if self.r.random() < .3:
                s += ind + '  if (%s) throw %s;\n' % (self.expr(), self.expr())
            s += ind + '}'
            m = self.r.randrange(3)
            if m != 1:
                s += ' catch (e) {\n%s  out.push("caught", typeof e);\n%s\n%s}' % (ind, self.block(d + 1, 1), ind)
            if m != 0:
                s += ' finally {\n%s\n%s}' % (self.block(d + 1, 1), ind)
            return s
        if k == 11 and self.fn < 3:
            self.fn += 1
            name = 'f%d' % self.r.randrange(1000)
            p = self.r.choice(self.vars)
            saved = self.loops, self.labels
            self.loops, self.labels = 0, []
            body = self.block(d + 1)
            self.loops, self.labels = saved
            s = ind + 'function %s(%s) {\n%s\n%s  return %s;\n%s}' % (name, p, body, ind, self.expr(), ind)
            self.funcs.append(name)
            self.fn -= 1
            return s
        if k == 12:
            return ind + 'for (const k in o) {\n%s  out.push(k);\n%s\n%s}' % (ind, self.block(d + 1, 1), ind) if self.loops < 3 else ind + 'out.push(1);'
        if k == 13:
            return ind + '%s = %s;' % (self.ch('o.x', 'o.z', 'arr[0]', 'o.w'), self.expr())
        if k == 14:
            return ind + '{\n%s  let %s = %s;\n%s  out.push(%s);\n%s}' % (ind, 't' + v, self.expr(), ind, 't' + v, ind)
        return ind + '%s;' % self.expr()

    def program(self):
        body = self.block(0, self.r.randrange(4, 9))
        return ('var a = 1, b = 2, c = 3, d = 0;\nvar o = { x: 1, y: "q", w: { v: 5 } };\n'
                'var arr = [3, 4, 5];\nvar out = [];\n'
                # (the text of a function is never the same)
                'Function.prototype.toString = () => "function";\n'
                'function main() {\n%s\n}\n'
                'try { main(); } catch (e) { out.push("top", String(e)); }\n'
                'print(JSON.stringify(out), a, b, c, d, JSON.stringify(o), arr.join());\n' % body)

if __name__ == '__main__':
    sys.stdout.write(G(int(sys.argv[1])).program())
