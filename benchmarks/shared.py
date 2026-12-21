"""Measure one Rust test linked to many requirements. Requires matching LLVM tools."""

import argparse
from pathlib import Path
import statistics
import subprocess
import tempfile
import time


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--rows", type=int, default=8)
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--coverage-only", action="store_true")
    args = parser.parse_args()
    if args.rows < 1 or args.runs < 1:
        parser.error("rows and runs must be positive")
    binary = args.binary.resolve(strict=True)
    ids = [f"R{i}" for i in range(args.rows)]
    mode = "coverage" if args.coverage_only else "mutation"
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        (root / "src").mkdir()
        (root / "Cargo.toml").write_text(
            '[package]\nname="shared"\nversion="0.1.0"\nedition="2024"\n'
        )
        (root / "forgecheck.toml").write_text(f"[verification]\n{mode}=true\n")
        (root / "requirements.toml").write_text("".join(
            f'[[requirement]]\nid="{key}"\ndescription="Reject zero"\n' for key in ids
        ))
        (root / "src/lib.rs").write_text(
            "pub fn positive(n:i32)->bool { n > 0 }\n"
            f"// spec: {','.join(ids)}\n"
            "#[test]\nfn boundary(){assert!(!positive(0));}\n"
        )
        subprocess.check_output([binary, "verify", ids[0]], cwd=root)
        samples = []
        for _ in range(args.runs):
            start = time.monotonic()
            report = subprocess.check_output([binary, "verify"], cwd=root)
            samples.append(time.monotonic() - start)
            marker = b"1 implementation lines observed" if args.coverage_only else b"1/1 detected"
            if report.count(marker) != len(ids):
                raise RuntimeError("unexpected evidence count")
        print(f"{mode}, {len(ids)} rows, {len(samples)} runs, median {statistics.median(samples):.3f}s")


if __name__ == "__main__":
    main()
