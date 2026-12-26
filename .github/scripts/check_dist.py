"""Verify the Python and Rust release archives against the current checkout."""

import argparse
import json
import re
import subprocess
import tarfile
import zipfile
from email.parser import BytesParser
from pathlib import Path

import tomllib
from packaging.tags import parse_tag
from packaging.utils import parse_wheel_filename
from packaging.version import Version

ROOT = Path(__file__).resolve().parents[2]
LICENSES = {"LICENSE", "THIRD_PARTY_NOTICES.txt"}
PLATFORMS = {
    "linux-x86_64": r"manylinux(?:2014|_2_17)_x86_64",
    "linux-arm64": r"manylinux(?:2014|_2_17)_aarch64",
    "macos-x86_64": r"macosx_\d+_\d+_x86_64",
    "macos-arm64": r"macosx_\d+_\d+_arm64",
    "windows-x86_64": r"win_amd64",
    "windows-arm64": r"win_arm64",
}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def inventory(names, expected):
    actual = set(names)
    require(len(actual) == len(names), "duplicate release entry")
    require(
        actual == expected,
        f"missing {sorted(expected - actual)}, unexpected {sorted(actual - expected)}",
    )


def sources():
    paths = LICENSES | {"README.md", "Cargo.toml", "Cargo.lock", "pyproject.toml"}
    paths.update(f"crates/ezvwx-core/{name}" for name in LICENSES | {"README.md"})
    for pattern in (
        "crates/ezvwx-*/Cargo.toml",
        "crates/ezvwx-*/src/**/*.rs",
        "crates/ezvwx-core/tests/*.rs",
        "src/ezvwx/*.py",
        "src/ezvwx/*.pyi",
        "src/ezvwx/py.typed",
        "tests/python/*.py",
    ):
        paths.update(path.relative_to(ROOT).as_posix() for path in ROOT.glob(pattern))
    return {name: (ROOT / name).read_bytes() for name in paths}


def check_metadata(data, version, readme):
    meta = BytesParser().parsebytes(data)
    require(
        (meta["Name"], meta["Version"]) == ("ezvwx", str(version)), "Python version"
    )
    require(meta["Requires-Python"] == ">=3.10", "Python requirement")
    require(meta["Provides-Extra"] == "cad2d", "missing cad2d extra")
    require(meta["License-Expression"] == "MIT", "expected MIT metadata")
    inventory(meta.get_all("License-File", []), LICENSES)
    require(meta.get_payload(decode=True).rstrip() == readme.rstrip(), "Python README")


def check_tar(path, prefix, sources, generated):
    files = {}
    with tarfile.open(path) as archive:
        for member in archive:
            require(
                member.isfile() and member.name.startswith(prefix + "/"), member.name
            )
            name = member.name[len(prefix) + 1 :]
            require(name not in files, f"duplicate {name}")
            files[name] = archive.extractfile(member).read()
    inventory(files, sources.keys() | generated)
    for name, data in sources.items():
        require(files[name] == data, f"{path.name} differs from checkout at {name}")
    return files


def check_crate(path, version, source):
    prefix = "crates/ezvwx-core/"
    files = {
        n.removeprefix(prefix): v for n, v in source.items() if n.startswith(prefix)
    }
    files["Cargo.toml.orig"] = files.pop("Cargo.toml")
    crate = check_tar(
        path, path.stem, files, {"Cargo.toml", "Cargo.lock", ".cargo_vcs_info.json"}
    )
    package = tomllib.loads(crate["Cargo.toml"].decode())["package"]
    require(
        (package["name"], package["version"], package["license"])
        == ("ezvwx-core", version, "MIT"),
        "Rust package metadata",
    )
    git = json.loads(crate[".cargo_vcs_info.json"])["git"]
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True)
    require(git["sha1"] == head.strip() and not git.get("dirty"), "crate revision")
    require(crate["LICENSE"] == source["LICENSE"], "crate license")


def check_wheel(path, version, source):
    name, release, build, tags = parse_wheel_filename(path.name)
    require(name == "ezvwx" and release == version and not build, path.name)
    require(all((t.interpreter, t.abi) == ("cp310", "abi3") for t in tags), path.name)
    platforms = [
        key
        for key, pattern in PLATFORMS.items()
        if all(re.fullmatch(pattern, tag.platform) for tag in tags)
    ]
    require(len(platforms) == 1, f"unexpected platform in {path.name}")
    platform = platforms[0]
    info = f"ezvwx-{version}.dist-info/"
    files = {
        name.removeprefix("src/"): data
        for name, data in source.items()
        if name.startswith("src/ezvwx/")
    }
    files.update({info + "licenses/" + name: source[name] for name in LICENSES})
    native = (
        "ezvwx/_core.pyd" if platform.startswith("windows") else "ezvwx/_core.abi3.so"
    )
    with zipfile.ZipFile(path) as wheel:
        generated = {native, info + "METADATA", info + "RECORD", info + "WHEEL"}
        inventory(wheel.namelist(), files.keys() | generated)
        for member, expected in files.items():
            require(wheel.read(member) == expected, f"{path.name} differs at {member}")
        check_metadata(wheel.read(info + "METADATA"), version, source["README.md"])
        metadata = BytesParser().parsebytes(wheel.read(info + "WHEEL"))
        declared = {
            tag for row in metadata.get_all("Tag", []) for tag in parse_tag(row)
        }
        require(tags == declared, f"inconsistent tags in {path.name}")
        binary = wheel.read(native).replace(b"\\", b"/")
        for marker in (b"/home/", b"/Users/", b"/.internal/", b"/a/ezvwx/ezvwx/"):
            require(marker not in binary, f"local path in {path.name}")
    return platform


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument(
        "--platform", choices=PLATFORMS, help="check just one local build"
    )
    args = parser.parse_args()
    dist = args.directory
    source = sources()
    version = tomllib.loads(source["Cargo.toml"].decode())["workspace"]["package"][
        "version"
    ]
    python_version = Version(version)
    package = f"ezvwx-{python_version}"
    sdist = dist / f"{package}.tar.gz"
    crate = dist / f"ezvwx-core-{version}.crate"
    wheels = sorted(dist.glob("*.whl"))
    inventory(
        [path.name for path in dist.iterdir()],
        {crate.name, sdist.name} | {path.name for path in wheels},
    )
    check_crate(crate, version, source)
    files = check_tar(sdist, package, source, {"PKG-INFO"})
    check_metadata(files["PKG-INFO"], python_version, source["README.md"])
    platforms = [check_wheel(path, python_version, source) for path in wheels]
    inventory(platforms, {args.platform} if args.platform else set(PLATFORMS))
    print(f"Verified {crate.name}, {sdist.name} and wheels for {', '.join(platforms)}")


if __name__ == "__main__":
    main()
