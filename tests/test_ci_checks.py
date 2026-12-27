#!/usr/bin/env python3
"""
tests/test_ci_checks.py — локальный прогон шагов из .github/workflows/ci.yml.

Повторяет джобы:
  lint    : cargo fmt --check, cargo clippy --all-targets --locked -D warnings,
            python3 tools/gen_tables.py --check
  test    : сборка QuickJS (кэш в ~/quickjs), cargo test --locked,
            cargo build --release --locked, run-tests.sh, run-modules.sh,
            run-sanitize.sh, run-heap.sh
  build   : cargo build --release --locked --target <host>,
            cargo build --locked --target <host>, проверка --version и -d
  release : тег (если задан) совпадает с версией в Cargo.toml

Запуск: python3 tests/test_ci_checks.py [--skip-qjs] [--skip-build] [--skip-test]
"""
import argparse
import hashlib
import os
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
QJS = "quickjs-2024-01-13"
QJS_SHA256 = "3c4bf8f895bfa54beb486c8d1218112771ecfc5ac3be1036851ef41568212e03"
QJS_DIR = Path.home() / "quickjs"
QJS_URL = f"https://bellard.org/quickjs/{QJS}.tar.xz"

def run(cmd, *, cwd=ROOT, env=None, check=True):
    print(f"\n$ {' '.join(cmd) if isinstance(cmd, list) else cmd}")
    merged = os.environ.copy()
    if env:
        merged.update(env)
    r = subprocess.run(cmd, cwd=cwd, env=merged, shell=isinstance(cmd, str))
    if check and r.returncode != 0:
        sys.exit(f"command failed ({r.returncode}): {cmd}")
    return r

def have(cmd):
    return shutil.which(cmd) is not None

def host_target():
    m = platform.machine().lower()
    sysname = platform.system().lower()
    arch = {"x86_64": "x86_64", "amd64": "x86_64", "aarch64": "aarch64", "arm64": "aarch64"}.get(m, m)
    os_part = {"linux": "unknown-linux-gnu", "darwin": "apple-darwin", "windows": "pc-windows-msvc"}[sysname]
    return f"{arch}-{os_part}"

def exe_suffix():
    return ".exe" if platform.system().lower() == "windows" else ""

# ---------- lint ----------
def job_lint():
    print("\n=== lint ===")
    run(["cargo", "fmt", "--check"])
    run(["cargo", "clippy", "--all-targets", "--locked", "--", "-D", "warnings"])
    run(["python3", "tools/gen_tables.py", "--check"])

# ---------- QuickJS ----------
def build_qjs():
    print("\n=== QuickJS ===")
    if (QJS_DIR / "qjs").exists() and (QJS_DIR / "qjsc").exists():
        print(f"QuickJS already in {QJS_DIR}")
        return
    QJS_DIR.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        tar = tmp / f"{QJS}.tar.xz"
        print(f"downloading {QJS_URL}")
        urllib.request.urlretrieve(QJS_URL, tar)
        h = hashlib.sha256(tar.read_bytes()).hexdigest()
        if h != QJS_SHA256:
            sys.exit(f"sha256 mismatch: {h} != {QJS_SHA256}")
        print("sha256 ok")
        with tarfile.open(tar, "r:xz") as tf:
            tf.extractall(tmp)
        src = tmp / QJS
        run(["make", "-C", str(src), f"-j{os.cpu_count() or 2}", "qjs", "qjsc"])
        shutil.copy2(src / "qjs", QJS_DIR / "qjs")
        shutil.copy2(src / "qjsc", QJS_DIR / "qjsc")

def allow_userns():
    # аналог шага "Allow user namespaces (--pid test)"
    if platform.system().lower() != "linux":
        return
    r = subprocess.run(
        ["sudo", "sysctl", "-w", "kernel.apparmor_restrict_unprivileged_userns=0"],
        capture_output=True, text=True,
    )
    if r.returncode == 0:
        print("user namespaces allowed")
    else:
        print("::warning::could not relax apparmor userns restriction; --pid test may fail")

# ---------- test ----------
def job_test(skip_qjs=False):
    print("\n=== test ===")
    if not skip_qjs:
        build_qjs()
    allow_userns()
    env = {"QJS_DIR": str(QJS_DIR)}
    run(["cargo", "test", "--locked"], env=env)
    run(["cargo", "build", "--release", "--locked"], env=env)
    for script in ["tests/run-tests.sh", "tests/run-modules.sh", "tests/run-sanitize.sh", "tests/run-heap.sh"]:
        run(["bash", script], env=env)

# ---------- build ----------
def job_build():
    print("\n=== build ===")
    target = host_target()
    exe = exe_suffix()
    env = {"CARGO_PROFILE_RELEASE_STRIP": "true"}
    run(["cargo", "build", "--release", "--locked", "--target", target], env=env)
    run(["cargo", "build", "--locked", "--target", target], env=env)
    rel = ROOT / "target" / target / "release" / f"jarona-decompile{exe}"
    dbg = ROOT / "target" / target / "debug" / f"jarona-decompile{exe}"
    for f in [rel, dbg]:
        if not f.exists():
            sys.exit(f"missing built binary: {f}")
    for f in [rel, dbg]:
        run([str(f), "--version"])
    run(f'"{rel}" -d tests/fixtures/04_classes.bin | grep -q "class "', check=True)

# ---------- release ----------
def job_release():
    print("\n=== release ===")
    tag = os.environ.get("GITHUB_REF_NAME") or os.environ.get("TAG")
    if not tag or not tag.startswith("v"):
        print("no v* tag in env (GITHUB_REF_NAME/TAG); skipping release check")
        return
    r = subprocess.run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1"],
        capture_output=True, text=True, cwd=ROOT,
    )
    if r.returncode != 0:
        sys.exit("cargo metadata failed")
    import json
    version = json.loads(r.stdout)["packages"][0]["version"]
    if version != tag.lstrip("v"):
        sys.exit(f"tag {tag} != Cargo.toml version {version}")
    print(f"tag {tag} matches Cargo.toml version {version}")

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--skip-qjs", action="store_true", help="не скачивать/собирать QuickJS")
    ap.add_argument("--skip-build", action="store_true")
    ap.add_argument("--skip-test", action="store_true")
    ap.add_argument("--only", choices=["lint", "test", "build", "release"], help="один джоб")
    a = ap.parse_args()

    only = a.only
    if only in (None, "lint"):
        job_lint()
    if only in (None, "test") and not a.skip_test:
        job_test(skip_qjs=a.skip_qjs)
    if only in (None, "build") and not a.skip_build:
        job_build()
    if only in (None, "release"):
        job_release()
    print("\nall CI checks passed locally.")

if __name__ == "__main__":
    main()