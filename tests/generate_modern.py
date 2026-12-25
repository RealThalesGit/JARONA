"""Random programs in the style of bundled scripts, for `roundtrip.py`: loops
left from the middle, block-scoped variables, destructuring, classes,
generators, async functions, spread and closures."""
import random, sys


class G:
    def __init__(self, seed):
        self.r = random.Random(seed)
        self.n = 0
        self.scope = [['a', 'b']]   # assignable variables
        self.const = []             # read-only variables
        self.loops = []             # labels (or None) of the loops around
        self.kind = 'plain'         # plain, gen, async
        self.this = False
        self.depth = 0
        self.funcs = 0
        self.fresh = set()          # loop variables closures must not outlive

    def ch(self, *xs):
        return self.r.choice(xs)

    def p(self, x):
        return self.r.random() < x

    def new(self, base='v'):
        self.n += 1
        return '%s%d' % (self.ch(base, 'item', 'cur', 'len'), self.n) if base == 'v' else '%s%d' % (base, self.n)

    # ------------------------------------------------------- expressions --

    def var(self):
        return self.r.choice([v for s in self.scope for v in s] + self.const)

    def target(self):
        return self.r.choice([v for s in self.scope for v in s])

    def atom(self):
        k = self.r.randrange(12)
        if k < 6:
            return self.var()
        if k < 8:
            return str(self.r.randrange(0, 9))
        if k == 8 and self.this:
            return self.ch('this.x', 'this.#p', 'this.y')
        return self.ch('o.x', 'o.in.y', 'arr.length', 'arr[1]', '"s"', 'null', 'undefined', 'o?.no?.z', 'arr.at?.(0)')

    def expr(self, d=0):
        if d > 2 or self.p(.35):
            return self.atom()
        e = lambda: self.expr(d + 1)
        if self.p(.25):
            return self.rare(e)
        k = self.r.randrange(17)
        if k < 4:
            return '(%s %s %s)' % (e(), self.ch('+', '-', '*', '&', '|'), e())
        if k < 6:
            return self.cond(d + 1)
        if k == 6:
            return '(%s %s %s)' % (e(), self.ch('&&', '||', '??'), e())
        if k == 7:
            return '(%s ? %s : %s)' % (self.cond(d + 1), e(), e())
        if k == 8:
            return '`%s${%s}-${%s}`' % (self.ch('', 'k'), e(), e())
        if k == 9:
            return '[%s, ...arr.slice(0, 2), %s].length' % (e(), e())
        if k == 10:
            return 'str({ ...o.in, k: %s, [%s]: %s })' % (e(), self.ch('"q"', '"q" + 1'), e())
        if k == 11:
            return '((%s, ...r) => [%s, r.length].join())(...arr, %s)' % ('z', 'z', e())
        if k == 12:
            return 'arr.map(q => %s).join()' % self.ch('q * 2', 'q + ' + self.var(), '({ q }).q')
        if k == 13:
            kind, self.kind = self.kind, None
            x, self.kind = e(), kind
            return '((u = %s, { x: w = 3 } = o) => str(u) + w)(%s)' % (x, self.ch('', 'undefined', '7'))
        if k == 14 and self.kind == 'async':
            return '(await %s)' % self.ch(e(), 'later(%s)' % e())
        if k == 15 and self.kind == 'gen':
            return '(yield %s)' % e()
        v = self.target()
        return self.ch('(%s++)' % v, '(--%s)' % v, '(%s = %s)' % (v, e()), '(%s += %s)' % (v, e()))

    def rare(self, e):
        k = self.r.randrange(16)
        v = self.target()
        if k == 0:
            return '(%s %s %s)' % (v, self.ch('??=', '||=', '&&='), e())
        if k == 1:
            return '(o.%s %s %s)' % (self.ch('x', 'n', 'in.y'), self.ch('??=', '||=', '&&=', '+=', '='), e())
        if k == 2:
            return self.ch('o.f?.(%s)', 'o?.["x"]?.[%s]', 'o.no?.(%s).z', 'str?.(%s)') % e()
        if k == 3:
            return 'tag`a${%s}b${%s}`' % (e(), e())
        if k == 4:
            return '(delete o.%s, "x" in o, %s)' % (self.ch('n', 'zz'), e())
        if k == 5:
            return '({ get g() { return %s; }, set g(v) { }, ["m" + 1](q) { return q; } }).g' % self.var()
        if k == 6:
            return 'String(BigInt.asIntN(8, %dn) ** 2n)' % self.r.randrange(999)
        if k == 7:
            return '(/%s/%s.test(%s))' % (self.ch('a+', '[/]', '\\d'), self.ch('', 'g', 'i'), e())
        if k == 8:
            return '(void %s, %s)' % (e(), e())
        if k == 9:
            return 'Math.max(...[%s, 2], %s)' % (e(), e())
        if k == 10:
            return '(typeof %s)' % self.ch('nowhere', e())
        if k == 11:
            # (neither `await` nor the outer `yield` in there)
            kind, self.kind = self.kind, None
            x, self.kind = e(), kind
            return '(function* () { const r = yield* [1, %s]; return r; })().next().value' % x
        if k == 12:
            return '(function () { return arguments.length + %s; })(%s)' % (self.ch('1', '(new.target ? 1 : 2)'), e())
        if k == 13:
            return '(arr[%s %% 3] = %s)' % (self.r.randrange(9), e())
        if k == 14:
            return '(%s ** 2 >>> 1)' % self.ch('a', '3', '(-b)')
        return '(arr.%s(%s), arr.length)' % (self.ch('includes', 'indexOf', 'concat'), e())

    def cond(self, d=1):
        e = lambda: self.expr(d + 1)
        k = self.r.randrange(6)
        if k < 4:
            return '(%s %s %s)' % (e(), self.ch('<', '>', '<=', '>=', '==', '!=', '===', '!=='), e())
        if k == 4:
            return '(%s %s %s)' % (self.atom(), self.ch('&&', '||'), self.atom())
        return '!%s' % self.atom()

    # -------------------------------------------------------- statements --

    def block(self, d, n=None):
        """Statements in a scope of their own."""
        self.scope.append([])
        nc = len(self.const)
        n = self.r.randrange(1, 5) if n is None else n
        s = [self.stmt(d) for _ in range(n)]
        self.scope.pop()
        del self.const[nc:]
        return s

    def leave(self):
        """A statement that leaves the loop or the function."""
        # (often what was made in this round of the loop)
        xs = ['return %s;' % self.expr(1), 'return %s;' % (self.scope[-1] or self.const or ['a'])[-1]]
        if self.loops:
            xs += ['break;', 'break;', 'break;', 'continue;', 'continue;']
            named = [l for l in self.loops if l]
            if named:
                l = self.r.choice(named)
                xs += ['break %s;' % l, 'continue %s;' % l]
        return self.r.choice(xs)

    def pattern(self):
        a, b, c = self.new(), self.new(), self.new()
        k = self.r.randrange(5)
        if k == 0:
            return '[%s, , %s = %s]' % (a, b, self.expr(2)), 'arr', [a, b]
        if k == 1:
            return '{ x: %s, no: %s = %s }' % (a, b, self.expr(2)), 'o', [a, b]
        if k == 2:
            return '{ in: { y: %s }, ...%s }' % (a, b), 'o', [a]
        if k == 3:
            return '[%s, ...%s]' % (a, b), 'arr', [a]
        return '[{ v: %s }, [%s, %s]]' % (a, b, c), '[{ v: %s }, arr]' % self.expr(1), [a, b, c]

    def decl(self):
        if self.p(.25):
            pat, val, names = self.pattern()
            self.scope[-1] += names
            return 'let %s = %s;' % (pat, val)
        v = self.new()
        if self.p(.4):
            s = 'const %s = %s;' % (v, self.expr())
            self.const.append(v)
        else:
            s = 'let %s%s;' % (v, ' = ' + self.expr() if self.p(.9) else '')
            self.scope[-1].append(v)
        return s

    def body(self, d):
        """Body of a loop: may be left anywhere, also right at its end."""
        g = self.new('g')
        # (a `break` here would be a way out of every loop without a condition)
        end = self.ch('return %s;' % g, 'throw new Error("g");') if self.p(.3) else self.ch(
            'break;', '{ out.push("g"); break; }')
        s = ['if (++%s > 7) %s' % (g, end)]
        self.scope.append([])
        nc = len(self.const)
        for _ in range(self.r.randrange(1, 5)):
            s.append(self.stmt(d))
            if self.p(.35):
                s.append('if (%s) %s' % (self.cond(), self.leave()))
            elif self.p(.2):
                s.append('if (%s) { %s %s }' % (self.cond(), self.stmt(d + 1), self.leave()))
        self.scope.pop()
        del self.const[nc:]
        return g, s

    def loop(self, d):
        lab = 'L%d' % self.n if self.p(.25) else None
        self.n += 1
        i = self.new('i')
        k = self.r.randrange(8)
        # QuickJS does not renew a captured variable on `continue`
        self.fresh.add(i)
        self.loops.append(lab)
        self.scope.append([])
        if k < 5:
            self.const.append(i)
        g, s = self.body(d + 1)
        if k < 3 and self.p(.5) and not any('continue' in x for x in s):
            s.insert(1, 'fs.push(() => %s);' % i)
        if k < 5:
            self.const.pop()
        c = self.cond()
        self.scope.pop()
        self.loops.pop()
        n = self.r.randrange(1, 5)
        j = self.new('j')
        head = {
            0: 'for (let %s = 0; ; %s++)' % (i, i),
            1: 'for (let %s = 0; %s < %d; %s++)' % (i, i, n, i),
            2: 'for (let %s = 0, %s = 5; ; %s++, %s--)' % (i, j, i, j),
            3: 'for (const %s of arr)' % i,
            4: 'for (const %s in o)' % i,
            5: 'while (%s)' % self.ch(c, 'true', 'true'),
            6: 'do',
            7: 'for (;;)',
        }[k]
        tail = ' while (%s);' % c if k == 6 else ''
        pre = '%s: ' % lab if lab else ''
        return 'let %s = 0;\n%s%s {\n%s\n}%s' % (g, pre, head, '\n'.join(s), tail)

    def search(self, d):
        """A loop that only ends with a value it has found, or with an error."""
        i, v, w = self.new('i'), self.new(), self.new()
        get = '%s++ > %d && [%s, %s]' % (i, self.r.randrange(4), i, self.expr(1))
        if self.kind == 'async' and self.p(.6):
            get = 'await later(%s)' % get
        elif self.kind == 'gen' and self.p(.6):
            get = '(yield %s, %s)' % (i, get)
        s = ['if (%s > 7) throw new Error("%s");' % (i, i), 'const %s = %s;' % (v, get)]
        if self.p(.3):
            s.append('const %s = %s && [%s];' % (w, v, v))
            v = w
        saved, self.loops, self.scope = self.loops, [], self.scope + [[]]
        self.const.append(v)
        found = [self.stmt(d + 2)] if self.p(.4) else []
        self.const.pop()
        self.loops, self.scope = saved, self.scope[:-1]
        if self.p(.2):
            found.append('fs.push(() => %s);' % v)
        found.append('return %s;' % self.ch(v, v, v, 'str(%s)' % v, '%s.length' % v))
        s.append(self.ch('if (%s) {\n%s\n}', 'if (!%s) continue;\n%s') % (v, '\n'.join(found)))
        s = '%s {\n%s\n}' % (self.ch('while (true)', 'for (;;)'), '\n'.join(s))
        if self.p(.4):
            x = self.new('i')
            s = 'for (const %s of arr) {\n%s\n}' % (x, s)
        if self.p(.6):
            s = 'try {\n%s\n} %s' % (s, self.ch('finally {\nout.push("f");\n}', 'catch (e) {\nout.push(str(%s));\n}' % i))
        return 'let %s = 0;\nif (%s) {\n%s\n}' % (i, self.cond(), s)

    def function(self, d, kind=None, method=False):
        saved = self.kind, self.loops, self.scope, self.this, self.const
        self.kind = kind or self.ch('plain', 'plain', 'gen', 'async')
        self.loops = []
        self.scope = [list(s) for s in self.scope]
        self.const = [c for c in self.const if c not in self.fresh]
        self.this = method
        ps, names = [], []
        for _ in range(self.r.randrange(0, 3)):
            v = self.new('p')
            names.append(v)
            ps.append(self.ch(v, '%s = %d' % (v, self.r.randrange(5)), '{ x: %s } = o' % v))
        self.scope.append(names)
        s = self.block(d + 1)
        s.append('return %s;' % self.expr())
        k = self.kind
        self.kind, self.loops, self.scope, self.this, self.const = saved
        return k, '(%s) {\n%s\n}' % (', '.join(ps), '\n'.join(s))

    def use(self, k, call):
        if k == 'gen':
            return 'out.push(str(take(%s)));' % call
        if k == 'async':
            if self.kind == 'async':
                return 'out.push(str(await %s));' % call
            return '%s.then(x => out.push(str(x)), x => out.push("rej"));' % call
        return 'out.push(str(%s));' % call

    def klass(self, d):
        name, base = self.new('K'), None
        s = []
        if self.p(.4):
            base = self.new('B')
            k, f = self.function(d, 'plain')
            s.append('class %s { constructor(q) { this.y = q; } get w() { return this.y; } base%s }' % (base, f))
        saved = self.this
        out = ['#p = %d;' % self.r.randrange(9), 'x = %s;' % self.r.randrange(9)]
        if self.p(.4):
            out.append('static s = [%s, this.name].length;' % self.r.randrange(9))
        if base:
            out.append('constructor(q) { %s super(q); this.x += q; }' % self.ch('', 'q++;', 'const t = q * 2; q = t;'))
        k, f = self.function(d, method=True)
        out.append({'plain': '', 'gen': '*', 'async': 'async '}[k] + 'm' + f)
        if self.p(.5):
            out.append('#q(v) { return this.#p + v; } set z(v) { this.#p = this.#q(v); }')
        else:
            out.append('set z(v) { this.#p++; }')
        if base and self.p(.6):
            out.append('base(...r) { return [super.base(...r), super.w].join(); }')
        self.this = saved
        s.append('class %s%s {\n%s\n}' % (name, ' extends ' + base if base else '', '\n'.join(out)))
        v = self.new('n')
        s.append('const %s = new %s(%d);\n%s.z = 2;' % (v, name, self.r.randrange(5), v))
        s.append(self.use(k, '%s.m(%s)' % (v, self.expr(1))))
        if base:
            s.append('out.push(str(%s.base(1)));' % v)
        return '\n'.join(s)

    def stmt(self, d):
        if d > 3:
            return 'out.push(str(%s));' % self.expr()
        if self.p(.12):
            return self.rare_stmt(d)
        k = self.r.randrange(20)
        if k < 5:
            return self.decl()
        if k < 7:
            return 'out.push(str(%s));' % self.expr()
        if k == 7:
            return '%s = %s;' % (self.target(), self.expr())
        if k < 10:
            s = 'if (%s) {\n%s\n}' % (self.cond(), '\n'.join(self.block(d + 1)))
            if self.p(.5):
                s += ' else {\n%s\n}' % '\n'.join(self.block(d + 1))
            return s
        if k < 14 and len(self.loops) < 3:
            return self.loop(d)
        if k == 14:
            s = 'try {\n%s\n}' % '\n'.join(self.block(d + 1))
            m = self.r.randrange(3)
            if m != 1:
                s += ' catch%s {\n%s\n}' % (self.ch('', ' (e)', ' ({ name })'), '\n'.join(self.block(d + 1, 1)))
            if m != 0:
                s += ' finally {\n%s\n}' % '\n'.join(self.block(d + 1, 1))
            return s
        if k == 15:
            a, b = self.target(), self.target()
            return self.ch('[%s, %s] = [%s, %s];' % (a, b, b, a), '({ x: %s, in: { y: %s = 2 } } = o);' % (a, b),
                           '[o.x, %s] = arr;' % a)
        if k == 16:
            v = self.var()
            return 'fs.push(() => %s);' % (v if v not in self.fresh else 'a')
        if k == 17 and self.funcs < 5:
            self.funcs += 1
            f = self.new('f')
            kind, body = self.function(d)
            head = {'plain': 'function ', 'gen': 'function* ', 'async': 'async function '}[kind]
            return 'const %s = %s%s;\n%s' % (f, head, body, self.use(kind, '%s(%s)' % (f, self.expr(1))))
        if k == 18 and self.funcs < 5:
            self.funcs += 1
            return self.klass(d)
        if k == 19:
            cs = []
            for c in self.r.sample(range(5), 3):
                s = self.block(d + 2, self.r.randrange(0, 3))
                end = self.ch('break;', 'break;', '', self.leave())
                cs.append('case %d: {\n%s\n%s\n}' % (c, '\n'.join(s), end))
            if self.p(.5):
                cs.append('default: {\n%s\n}' % '\n'.join(self.block(d + 2, 1)))
            return 'switch ((%s) | 0) {\n%s\n}' % (self.expr(), '\n'.join(cs))
        return '%s;' % self.expr()

    def rare_stmt(self, d):
        k = self.r.randrange(11)
        if k > 8:
            return self.search(d)
        if k == 0:
            l = self.new('B')
            s = self.block(d + 1)
            s.insert(self.r.randrange(len(s) + 1), 'if (%s) break %s;' % (self.cond(), l))
            return '%s: {\n%s\n}' % (l, '\n'.join(s))
        if k == 1:
            v = self.new('h')
            return 'if (%s) { var %s = %s; }\nout.push(str(%s));' % (self.cond(), v, self.expr(), v)
        if k == 2:
            return 'if (%s) throw new Error(str(%s));' % (self.cond(), self.expr(1))
        if k == 3 and self.kind == 'async':
            i = self.new('i')
            self.const.append(i)
            s = self.block(d + 1)
            self.const.pop()
            return 'for await (const %s of [later(1), %s]) {\nout.push(str(%s));\n%s\n}' % (
                i, self.expr(), i, '\n'.join(s))
        if k == 4 and self.modern:
            n = self.new('S')
            return ('class %s { static #c = %s; static { this.k = %s.#c; } static get c() { return %s.#c; } '
                    'static has(x) { return #c in x; } }\nout.push(str([%s.k, %s.c, %s.has(%s), %s.has({})]));'
                    % (n, self.r.randrange(9), n, n, n, n, n, n, n))
        if k == 5:
            x, y = self.new('i'), self.new('i')
            return 'for (const [%s, { length: %s }] of Object.entries({ p: "ab", q: [1] })) {\nout.push(%s + %s);\n}' % (
                x, y, x, y)
        if k == 6:
            v = self.new('t')
            return 'const %s = { a: %s, f() { return super.toString === {}.toString && this.a; } };\nout.push(str(%s.f()));' % (
                v, self.expr(1), v)
        if k == 7:
            return 'if (%s) %s\nelse if (%s) %s\nelse %s' % (
                self.cond(), 'out.push(1);', self.cond(), 'out.push(2);', 'out.push(3);')
        return ';'

    def program(self, modern=True):
        self.modern = modern  # static blocks, `#x in y` (not in QuickJS 2023)
        kind = self.ch('plain', 'plain', 'async')
        self.kind = kind
        body = '\n'.join(self.block(0, self.r.randrange(4, 9)))
        return '''var a = 1, b = 2;
var o = { x: 1, in: { y: 4 }, s: "q" };
var arr = [3, 4, 5], out = [], fs = [];
Function.prototype.toString = () => "function";
function str(x) { return typeof x === "object" && x ? JSON.stringify(x) : String(x); }
function tag(s, ...x) { return s.raw.join("_") + x.length; }
function later(x) { return new Promise(r => r(x)); }
function take(g) {
  const r = [];
  let x;
  while (!(x = g.next(r.length)).done && r.length < 6) r.push(str(x.value));
  return r.concat("=" + str(x.value), str(g.return(7).value));
}
%sfunction main() {
%s
}
function done(x) {
  out.push(str(x));
  for (const f of fs) { try { out.push(str(f())); } catch (e) { out.push(e.name); } }
  print(out.join("|").slice(0, 20000), a, b, str(o), arr.join());
}
%s
''' % ('async ' if kind == 'async' else '', body,
       'main().then(done, e => done(e.name));' if kind == 'async' else
       'try { a = main(); } catch (e) { out.push(e.name); }\nlater(0).then(() => later(0)).then(done);')


if __name__ == '__main__':
    sys.stdout.write(G(int(sys.argv[1])).program())
