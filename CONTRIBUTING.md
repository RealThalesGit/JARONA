
# Contributing to JARONA

Thanks for wanting to help. JARONA is a decompiler for QuickJS byte code, and most of its coverage comes from people reporting the files that break it. You do not need to write Rust to be useful here — a good bug report with a sample file is often worth more than a patch.

This file explains how to report problems, how to build and test locally, and what a good pull request looks like.

## Reporting a problem

Open an issue at <https://github.com/RealThalesGit/JARONA/issues>. The most useful reports include:

- **The input file.** A `.bin` or `.c` produced by `qjsc`. If you cannot share the original source, a small synthetic script that reproduces the problem is enough — the byte code is what matters.
- **The QuickJS or Frida version.** Run `jarona-decompile -s yourfile.bin` and paste the output, even if it looks wrong.
- **What you expected and what you got.** For a wrong decompilation, include the output and the JavaScript it should have produced. For a round-trip failure, include the `--verify` command and its output.
- **The exact command line** you ran, and the JARONA version (`jarona-decompile --version`).

If a file fits no known release, or JARONA prints a warning about it, say so — that is a supported-release gap, and it is the easiest kind of issue to act on.

Please do not attach proprietary or personal scripts. A minimal reproducer is better for everyone, and it keeps the issue usable as a test case later.

## Building and testing locally

You need Rust 1.74 or later.

```bash
git clone https://github.com/RealThalesGit/JARONA.git
cd JARONA
cargo build --release --locked
```

The test suite needs a QuickJS build for the round-trip tests. See [docs/testing.md](docs/testing.md) for the setup; the short version is that the CI builds QuickJS 2024-01-13 and sets `QJS_DIR` to it. Run the same checks CI runs before opening a pull request:

```bash
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
python3 tools/gen_tables.py --check
cargo test --locked
bash tests/run-tests.sh
bash tests/run-modules.sh
bash tests/run-sanitize.sh
bash tests/run-heap.sh
```

If you are adding support for a new QuickJS or Frida release, the generated tables are part of the change — run `python3 tools/gen_tables.py` and commit the result, and `--check` will keep it honest.

## Pull requests

Keep them small and focused. A pull request that fixes one decompilation bug and adds the test that proves it is much easier to review than one that also reformats a module.

- **Add a test.** Every bug fix should come with a test that fails before the change and passes after. For decompiler bugs, a round-trip test (compile, decompile, compile again, compare) is the usual form. See [docs/testing.md](docs/testing.md) for where tests live and how fixtures are organized.
- **Update the docs** if you change an option, a supported release, or a limitation. The README and `docs/` are the user-facing contract.
- **Do not add dependencies** without a reason in the pull request. JARONA is a single binary and tries to stay that way.
- **Do not change the output format** casually. The decompiled JavaScript is the product; changes to it should be deliberate and covered by tests.
- **Keep the crate warning-free** under `clippy -D warnings`, and format with `cargo fmt`.

A good pull request description says what was wrong, what the change does, and how you verified it. If it fixes an issue, link it.

## Adding a supported release

Support for a new QuickJS or Frida version usually means:

1. A sample compiled with that release, added as a fixture.
2. Any byte-code or constant-pool differences handled in the parser.
3. Regenerated tables (`python3 tools/gen_tables.py`).
4. A round-trip test for the new fixture.
5. An entry in the supported-releases table in the README, with the version and any notes (endianness, build options).

If you only have the sample and not the fix, open an issue with it — that is still a contribution.

## Style

- Rust: standard `rustfmt`, `clippy` clean. Match the surrounding code.
- Documentation: plain, direct, no marketing. The README is a reference, not a pitch.
- Commit messages: a short imperative subject line, and a body that explains why when the change is not obvious. "Fix decompilation of `try`/`finally` with `return`" is better than "fix bug".

## License

By contributing, you agree that your contributions are licensed under the [MIT License](LICENSE), the same license as the project.
