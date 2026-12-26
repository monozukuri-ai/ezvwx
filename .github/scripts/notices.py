"""Generate notices from the exact source packages resolved by Cargo."""

import argparse
import json
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CORE = ROOT / "crates/ezvwx-core"

# Use the MIT terms for dual-licensed crates and retain additional data licenses.
LICENSES = {
    "MIT": ("LICENSE",),
    "MIT OR Apache-2.0": ("LICENSE-MIT",),
    "MIT/Apache-2.0": ("LICENSE-MIT",),
    "Apache-2.0 OR MIT": ("LICENSE-MIT",),
    "(Apache-2.0 OR MIT) AND BSD-3-Clause": (
        "COPYRIGHT",
        "LICENSE-MIT",
        "LICENSE-WHATWG",
    ),
    "(MIT OR Apache-2.0) AND Unicode-3.0": ("LICENSE-MIT", "LICENSE-UNICODE"),
    "Apache-2.0 WITH LLVM-exception": ("LICENSE",),
    "BSD-3-Clause": ("COPYING",),
}


def render(packages):
    texts = {}
    lines = [
        "Third-party notices for Rust dependencies",
        "",
        "This inventory includes build dependencies and platform-specific crates.",
        "The numbers refer to the license texts and notices below.",
        "",
    ]
    for package in sorted(packages, key=lambda p: (p["name"], p["version"])):
        name = f"{package['name']} {package['version']}"
        license_id = package["license"]
        if license_id not in LICENSES:
            raise ValueError(f"Review the terms of {name} ({license_id})")
        directory = Path(package["manifest_path"]).parent
        references = []
        for filename in LICENSES[license_id]:
            body = (directory / filename).read_text(encoding="utf-8")
            body = "\n".join(line.rstrip() for line in body.strip().splitlines())
            references.append(f"[{texts.setdefault(body, len(texts) + 1)}]")
        lines.append(f"{name}  {license_id}  {' '.join(references)}")
    for body, number in texts.items():
        lines.extend(["", f"[{number}]", "", body])
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    metadata = json.loads(
        subprocess.check_output(
            ["cargo", "metadata", "--locked", "--format-version=1"], cwd=ROOT
        )
    )
    packages = {p["id"]: p for p in metadata["packages"]}
    graph = {n["id"]: n["dependencies"] for n in metadata["resolve"]["nodes"]}
    for directory, root in [(ROOT, "ezvwx-python"), (CORE, "ezvwx-core")]:
        todo = [i for i in metadata["workspace_members"] if packages[i]["name"] == root]
        if len(todo) != 1:
            raise ValueError(f"Missing or ambiguous workspace package {root}")
        seen = set()
        while todo:
            key = todo.pop()
            if key not in seen:
                seen.add(key)
                todo.extend(graph[key])
        body = render(p for i, p in packages.items() if i in seen and p["source"])
        path = directory / "THIRD_PARTY_NOTICES.txt"
        if args.check:
            if path.read_bytes() != body.encode():
                raise SystemExit(
                    f"Update {path.name} with python .github/scripts/notices.py"
                )
        else:
            path.write_bytes(body.encode())


if __name__ == "__main__":
    main()
