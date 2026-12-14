"""Enforce workspace inventory, dependency edges, lint inheritance and file size."""
import json
import os
from pathlib import Path
import posixpath
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
EDGES = {
    "hf-domain": [], "hf-application": ["hf-domain"], "hf-contracts": [],
    "hf-storage": ["hf-application", "hf-domain", "rusqlite", "sha2"],
    "hf-backends": ["hf-application", "hf-domain"],
    "hf-platform": ["hf-application", "hf-domain", "libproc", "sysctl", "nix", "rustix", "hf-sys"],
    "hf-interfaces": ["hf-application", "hf-domain", "serde_json", "base64", "toml"],
    "hf-host": ["hf-application", "hf-domain", "hf-storage", "hf-backends", "hf-platform", "hf-interfaces"],
    "hf-architecture": ["syn"],
    "hf-fixture-seed": ["hf-domain", "hf-application", "hf-storage", "hf-platform", "hf-interfaces"],
    "hf-sys": ["libc"],
}
BINS = {
    "hf-host": {"harflow-engine-scaffold": "src/main.rs", "harflow-ctl": "src/ctl/main.rs", "harflow-setup": "src/setup/main.rs"},
    "hf-architecture": {"hf-architecture": "src/main.rs"},
    "hf-fixture-seed": {"hf-fixture-seed": "src/main.rs"},
}
# Every layer keeps its public ctl code in a `ctl` module: the module root `src/ctl.rs`
# and the tree `src/ctl/`. This is a text screen, not a proof: it rejects the names of
# the private fixture, owner-runtime and storage-qualification machinery, module
# redirection and file inclusion, and any `hf_storage` path in the host ctl tree that is
# not allowlisted. It does not analyse what permitted code does.
CTL_CRATES = ("hf-domain", "hf-application", "hf-platform", "hf-interfaces", "hf-host")
CTL_TREES = [f"crates/{crate}/src/ctl" for crate in CTL_CRATES]
CTL_ROOTS = [f"crates/{crate}/src/ctl.rs" for crate in CTL_CRATES]
CTL_FORBIDDEN = re.compile(r"fixture|owner_runtime|st04|qualification|probe", re.IGNORECASE)
# Wire keys that contracts/v1 requires verbatim and that contain a forbidden word. Only the exact
# quoted occurrence is exempt; widening this set is a deliberate reviewed edit.
CTL_CONTRACT_KEYS = {"time_qualification"}
CTL_REDIRECT = re.compile(r"#\s*!?\s*\[\s*path\b|\binclude(_str|_bytes)?\s*!")
HOST_CTL_TREE = "crates/hf-host/src/ctl"
# Widening this list is a deliberate edit: a new opener or writer must be reviewed here.
HOST_STORAGE_ALLOWED = {
    "hf_storage::SCHEMA_VERSION", "hf_storage::APPLICATION_ID",
    # The read-only session and its typed snapshot: no writer, opener of a mutable store or fixture surface.
    "hf_storage::ReadSession", "hf_storage::Limits", "hf_storage::Error",
    "hf_storage::ReadRefusal", "hf_storage::TaskSnapshot",
    # Snapshot-bound Statistics view and its read values. They expose no writer.
    "hf_storage::StatisticsIndexView", "hf_storage::StatisticsIndexKey", "hf_storage::StatisticsIndexRow",
    # The reviewed read-only watch session, opener and bounded monotonic control.
    "hf_storage::OpenWatch", "hf_storage::WatchSession", "hf_storage::RealWatchControl",
    # The pure mapping of a store error to the ctl read failure; it opens and writes nothing.
    "hf_storage::store_failure",
    # The pure SHA-256 adapter: no I/O and no authority; it hashes a recovery inventory.
    "hf_storage::Sha256Digest",
    # The approved operation-bound recovery session; no mutable Store is exposed.
    "hf_storage::MaintenanceSession",
}
HOST_STORAGE_PATH = re.compile(r"\bhf_storage\b(?:\s*::\s*\w+)?")

# rustc enforces the unsafe boundary: `forbid` in every other crate, `deny` in hf-sys. The script
# pins each reviewed hf-sys `unsafe_code` expectation as an outer attribute on its `let ... = unsafe {`
# statement, by counting the token in the raw text, and rejects macro definitions in hf-sys and
# in-repo Cargo/rustc configuration that could lower lint levels (with a stable toolchain pin).
# Environment RUSTFLAGS and the caller's own Cargo home config are outside the guard. What the
# block contains is a human-review responsibility. The screen outside hf-sys is defence in depth.
SYS = "hf-sys"
SYS_SRC = "crates/hf-sys/src"
MACOS = 'cfg(target_os = "macos")'
MACOS_LINUX_GNU = 'cfg(any(target_os = "macos", all(target_os = "linux", target_env = "gnu")))'
MACOS_LINUX = 'cfg(any(target_os = "macos", target_os = "linux"))'
LIBC_REQ = "=0.2.191"
CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"
# Strings are consumed before comments so that a "//" inside a literal cannot hide code.
SOURCE_NOISE = re.compile(
    r'(?P<string>b?\'(?:\\.|[^\'\\])\'|b?r(?P<hashes>#*)".*?"(?P=hashes)|b?"(?:\\.|[^"\\])*")|//[^\n]*|/\*.*?\*/',
    re.DOTALL,
)
SYS_EXPECT_STATEMENT = re.compile(
    r'#\[\s*expect\s*\(\s*unsafe_code\s*,\s*reason\s*=\s*"[^"]*"\s*,?\s*\)\s*\]'
    r"\s*let\s+\w+\s*=\s*unsafe\s*\{"
)
MACRO_RULES = re.compile(r"\bmacro_rules\b")
STABLE_CHANNEL = re.compile(r"\d+\.\d+\.\d+")
UNSAFE_CODE_TOKEN = re.compile(r"\bunsafe_code\b")
UNSAFE_BLOCK = re.compile(r"\bunsafe\s*\{")
UNSAFE_OTHER = re.compile(r"\bunsafe\s*(fn\b|impl\b|trait\b|extern\b)|#\s*!?\s*\[\s*unsafe\s*\(")
UNSAFE_LINT_RELAX = re.compile(r"\b(allow|warn|expect)\s*\([^)]*\bunsafe_code")
# Textual guard on who names the hf-sys crate: the caller kernel-record reader and its OS test.
# Every form of the bare token counts (use, `::hf_sys`, `extern crate hf_sys as x`). The allowed
# files may not use `pub use`, `pub extern crate` or `macro_rules!`, so nothing they import can be
# re-exported or aliased outward. In hf-platform, `include!` and any `path =` inside an attribute
# (including `cfg_attr`; normal and raw strings) that is absolute, contains `..` or names an
# allowed file by path suffix are rejected; sibling `#[path]` modules and `include_str!` stay.
# Text is scanned with comments removed and strings masked. Not a proof over all references.
SYS_USERS = {
    "crates/hf-platform/src/task_runtime/caller/kernel_reader.rs",
    "crates/hf-platform/tests/caller_system_reader.rs",
    "crates/hf-platform/src/process/linux_spawn.rs",
}
SYS_TOKEN = re.compile(r"\bhf_sys\b")
SYS_PUB = re.compile(r"\bpub\b(?:\s*\([^)]*\))?\s*(?:use|extern)\b")
ATTRIBUTE = re.compile(r"#\s*!?\s*\[(?P<body>[^\]]*)\]")
PATH_VALUE = re.compile(r'\bpath\s*=\s*"\x00(?P<index>\d+)\x00"')
INCLUDE_CODE = re.compile(r"\binclude\s*!")
PLATFORM = "crates/hf-platform/"

def mask_noise(text):
    """Remove comments and replace each string literal with a numbered placeholder."""
    strings = []
    def replace(match):
        if match.group("string") is None:
            return " "
        strings.append(match.group(0))
        return f'"\x00{len(strings) - 1}\x00"'
    return SOURCE_NOISE.sub(replace, text), strings

def literal_value(literal):
    return re.sub(r'^b?r?#*"|"#*$', "", literal)

def path_attribute_escapes(text, strings, directory, root):
    allowed = [user.casefold() for user in SYS_USERS]
    for attribute in ATTRIBUTE.finditer(text):
        for found in PATH_VALUE.finditer(attribute.group("body")):
            target = literal_value(strings[int(found.group("index"))])
            if "\\" in target:
                return True
            normal = posixpath.normpath(target)
            if normal.startswith("/") or ".." in normal.split("/"):
                return True
            folded = normal.casefold()
            if any(user == folded or user.endswith("/" + folded) for user in allowed):
                return True
            resolved = directory / normal
            if resolved.exists() and any(
                (root / user).exists() and os.path.samefile(resolved, root / user) for user in SYS_USERS
            ):
                return True
    return False

def workspace_lints(root):
    import tomllib
    lints = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8")).get("workspace", {}).get("lints", {})
    if lints.get("rust") != {"unsafe_code": "forbid"}:
        raise ValueError("Workspace lints must forbid unsafe_code")
    return lints.get("clippy")

def check_sys_dependencies(packages, root):
    for package in packages:
        for dependency in package["dependencies"]:
            if dependency["name"] == "libc" and (
                package["name"] != SYS
                or dependency.get("req") != LIBC_REQ
                or dependency.get("source") != CRATES_IO
                or "path" in dependency
                or dependency.get("uses_default_features") is not False
                or dependency.get("features") != []
                or dependency.get("optional") is not False
                or dependency.get("target") != MACOS_LINUX_GNU
                or dependency.get("rename") is not None
            ):
                raise ValueError("libc requires hf-sys-only exact registry macOS/Linux GNU policy")
            if dependency["name"] == SYS and (
                package["name"] != "hf-platform"
                or dependency.get("source") is not None
                or dependency.get("req") != "*"
                or "path" not in dependency
                or Path(dependency["path"]).resolve() != (root / SYS_SRC).parent.resolve()
                or dependency.get("uses_default_features") is not True
                or dependency.get("features") != []
                or dependency.get("optional") is not False
                or dependency.get("target") != MACOS_LINUX_GNU
                or dependency.get("rename") is not None
            ):
                raise ValueError("hf-sys requires platform-only macOS/Linux GNU path dependency policy")

def check_sys_package(package, parsed, clippy):
    if parsed.get("lints") != {"rust": {"unsafe_code": "deny"}, "clippy": clippy}:
        raise ValueError("hf-sys lint policy drifted from deny unsafe_code plus the workspace clippy table")
    folder = Path(package["manifest_path"]).parent.resolve()
    targets = package["targets"]
    if (
        len(targets) != 1
        or targets[0]["kind"] != ["lib"]
        or targets[0].get("crate_types", ["lib"]) != ["lib"]
        or Path(targets[0]["src_path"]).resolve() != folder / "src/lib.rs"
        or (folder / "build.rs").exists()
    ):
        raise ValueError("hf-sys permits only the conventional src/lib.rs library target and no build script")

def strip_noise(text):
    return SOURCE_NOISE.sub(lambda match: '""' if match.group("string") is not None else "", text)

def check_sys_text(text, expected=1):
    if CTL_REDIRECT.search(text):
        raise ValueError("Module redirection and file inclusion are forbidden in hf-sys")
    if MACRO_RULES.search(text):
        raise ValueError("Macro definitions are forbidden in hf-sys")
    if len(UNSAFE_CODE_TOKEN.findall(text)) != expected:
        raise ValueError("hf-sys unsafe_code expectation count drifted")
    if SYS_EXPECT_STATEMENT.search(text) is None:
        raise ValueError("hf-sys requires the unsafe_code expectation directly on the unsafe let statement")

def check_rustc_config(root):
    import tomllib
    for name in ("config", "config.toml"):
        for path in root.rglob(f".cargo/{name}"):
            if not {"target", ".git"} & set(path.relative_to(root).parts):
                raise ValueError(f"In-repo Cargo configuration is forbidden: {path}")
    manifest = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    if "cargo-features" in manifest:
        raise ValueError("cargo-features in the root manifest is forbidden")
    if any("rustflags" in profile for profile in manifest.get("profile", {}).values()):
        raise ValueError("rustflags in a root manifest profile is forbidden")
    if (root / "rust-toolchain").exists():
        raise ValueError("A legacy rust-toolchain file is forbidden")
    toolchain = root / "rust-toolchain.toml"
    if not toolchain.is_file():
        raise ValueError("rust-toolchain.toml is required")
    channel = tomllib.loads(toolchain.read_text(encoding="utf-8")).get("toolchain", {}).get("channel")
    if not isinstance(channel, str) or not STABLE_CHANNEL.fullmatch(channel):
        raise ValueError("rust-toolchain.toml must pin a stable numeric channel")

def check_unsafe_sources(root):
    sys_src = (root / SYS_SRC).resolve()
    sys_text = ""
    sys_boundaries = {}
    for folder in [root / "crates", root / "tools"]:
        for path in folder.rglob("*.rs"):
            raw = path.read_text(encoding="utf-8")
            if path.resolve().is_relative_to(sys_src):
                sys_text += raw + "\n"
                if UNSAFE_CODE_TOKEN.search(raw) or UNSAFE_BLOCK.search(strip_noise(raw)):
                    sys_boundaries[path.relative_to(root).as_posix()] = raw
                continue
            text = strip_noise(raw)
            if UNSAFE_BLOCK.search(text) or UNSAFE_OTHER.search(text) or UNSAFE_LINT_RELAX.search(text):
                raise ValueError(f"unsafe code or an unsafe_code lint relaxation outside hf-sys: {path}")
    check_sys_text(sys_text, 2)
    if set(sys_boundaries) != {"crates/hf-sys/src/read_into.rs", "crates/hf-sys/src/linux_spawn.rs"}:
        raise ValueError("hf-sys unsafe boundary files drifted")
    for boundary in sys_boundaries.values():
        check_sys_text(boundary)
        if len(UNSAFE_BLOCK.findall(strip_noise(boundary))) != 1 or UNSAFE_OTHER.search(strip_noise(boundary)):
            raise ValueError("hf-sys requires exactly one unsafe block per pinned boundary")

def check_sys_references(root):
    sys_crate = (root / SYS_SRC).resolve().parent
    for folder in [root / "crates", root / "tools"]:
        for path in folder.rglob("*.rs"):
            if path.resolve().is_relative_to(sys_crate):
                continue
            relative = path.relative_to(root).as_posix()
            text, strings = mask_noise(path.read_text(encoding="utf-8"))
            if SYS_TOKEN.search(text) and relative not in SYS_USERS:
                raise ValueError(f"hf_sys is referenced outside its allowed readers: {path}")
            if relative in SYS_USERS:
                if SYS_PUB.search(text):
                    raise ValueError(f"hf_sys must not be re-exported (no pub use or pub extern crate): {path}")
                if MACRO_RULES.search(text):
                    raise ValueError(f"Macro definitions are forbidden in hf_sys readers: {path}")
            if relative.startswith(PLATFORM) and (INCLUDE_CODE.search(text) or path_attribute_escapes(text, strings, path.parent, root)):
                raise ValueError(f"Module redirection leaving its folder or code inclusion in hf-platform: {path}")

def check_ctl_sources(root):
    files = [root / path for path in CTL_ROOTS if (root / path).is_file()]
    for tree in CTL_TREES:
        files.extend((root / tree).rglob("*.rs"))
    for path in files:
        text = path.read_text(encoding="utf-8")
        for key in CTL_CONTRACT_KEYS:
            text = text.replace(f'"{key}"', '""')
        found = CTL_FORBIDDEN.search(text)
        if found:
            raise ValueError(f"Forbidden name {found.group(0)!r} in ctl code: {path}")
        if CTL_REDIRECT.search(text):
            raise ValueError(f"Module redirection or file inclusion in ctl code: {path}")
    for path in (root / HOST_CTL_TREE).rglob("*.rs"):
        for found in HOST_STORAGE_PATH.findall(path.read_text(encoding="utf-8")):
            if re.sub(r"\s+", "", found) not in HOST_STORAGE_ALLOWED:
                raise ValueError(f"hf_storage path {found!r} is not allowlisted for host ctl code: {path}")

def validate(metadata, root):
    members = set(metadata["workspace_members"])
    packages = [package for package in metadata["packages"] if package["id"] in members]
    if {package["name"] for package in packages} != set(EDGES):
        raise ValueError("Workspace package inventory changed")
    clippy = workspace_lints(root)
    for package in packages:
        for dependency in package["dependencies"]:
            if dependency["name"] not in EDGES[package["name"]] or dependency["kind"] is not None:
                raise ValueError(f"Forbidden dependency: {package['name']} -> {dependency['name']}")
        for dependency in package["dependencies"]:
            if dependency["name"] == "base64" and (
                package["name"] != "hf-interfaces"
                or dependency.get("req") != "=0.22.1"
                or dependency.get("uses_default_features") is not False
                or dependency.get("features") != ["alloc"]
                or dependency.get("optional") is not False
                or dependency.get("target") is not None
                or dependency.get("rename") is not None
            ):
                raise ValueError("base64 requires interfaces-only exact alloc feature policy")
            if dependency["name"] == "sha2" and (
                package["name"] != "hf-storage"
                or dependency.get("req") != "=0.10.9"
                or dependency.get("uses_default_features") is not False
                or dependency.get("features") != []
                or dependency.get("optional") is not False
                or dependency.get("target") is not None
                or dependency.get("rename") is not None
            ):
                raise ValueError("sha2 requires storage-only exact reviewed version and no features")
            os_wrappers = {
                "rustix": ("=1.1.5", ["fs", "std"], MACOS_LINUX),  # descriptor-relative RENAME_NOREPLACE
                "libproc": ("=0.14.11", [], MACOS),
                "sysctl": ("=0.7.1", [], MACOS),
                # "dir" lets the state observer list directories from a pinned descriptor
                # (nix's dir module is feature-gated; the feature adds no crate). nix is the one
                # wrapper that is not macOS-only: the portable setup runner kills a process group and
                # checks execute permission on every Unix.
                "nix": ("=0.31.3", ["dir", "fs", "poll", "process", "signal", "socket", "user"], "cfg(unix)"),
            }
            if dependency["name"] in os_wrappers:
                version, features, target = os_wrappers[dependency["name"]]
                if (
                    package["name"] != "hf-platform"
                    or dependency.get("req") != version
                    or dependency.get("uses_default_features") is not False
                    or dependency.get("features") != features
                    or dependency.get("optional") is not False
                    or dependency.get("target") != target
                    or dependency.get("rename") is not None
                ):
                    raise ValueError(f"{dependency['name']} requires platform-only exact {target} wrapper policy")
            if dependency["name"] == "toml" and (
                package["name"] != "hf-interfaces"
                or dependency.get("req") != "=1.2.3"
                or dependency.get("uses_default_features") is not False
                or dependency.get("features") != ["parse"]
                or dependency.get("optional") is not False
                or dependency.get("target") is not None
                or dependency.get("rename") is not None
            ):
                raise ValueError("toml requires interfaces-only exact parse-only feature policy")
            if dependency["name"] == "rusqlite" and (
                dependency.get("req") != "=0.41.1"
                or dependency.get("uses_default_features") is not False
                or dependency.get("features") != ["bundled"]
                or dependency.get("optional") is not False
                or dependency.get("target") is not None
                or dependency.get("rename") is not None
            ):
                raise ValueError("rusqlite requires exact reviewed version and bundled-only features")
        for dependency in package["dependencies"]:
            if dependency["name"] == "serde_json" and (
                package["name"] != "hf-interfaces"
                or dependency.get("req") != "=1.0.154"
                or dependency.get("uses_default_features") is not False
                or dependency.get("features") != ["std"]
                or dependency.get("optional") is not False
                or dependency.get("target") is not None
                or dependency.get("rename") is not None
            ):
                raise ValueError("serde_json requires interfaces-only exact reviewed version and std-only features")
        manifest_path = Path(package["manifest_path"])
        if package["name"] == "hf-domain":
            expected = (manifest_path.parent / "src/lib.rs").resolve()
            if any(target["kind"] != ["lib"] or Path(target["src_path"]).resolve() != expected for target in package["targets"]):
                raise ValueError("Domain permits only the conventional src/lib.rs library target")
            if (manifest_path.parent / "build.rs").exists():
                raise ValueError("Domain build scripts are forbidden")
        manifest = manifest_path.read_text(encoding="utf-8")
        import tomllib
        parsed = tomllib.loads(manifest)
        if package["name"] == SYS:
            check_sys_package(package, parsed, clippy)
        elif parsed.get("lints") != {"workspace": True}:
            raise ValueError(f"Workspace lint inheritance missing: {package['name']}")
        bins = {
            target["name"]: Path(target["src_path"]).resolve().relative_to(manifest_path.parent.resolve()).as_posix()
            for target in package["targets"] if "bin" in target["kind"]
        }
        if bins != BINS.get(package["name"], {}):
            raise ValueError(f"Binary inventory changed: {package['name']}")
        if package["name"] == "hf-host":
            settings = parsed.get("package", {})
            if settings.get("autobins") is not False or settings.get("default-run") != "harflow-ctl":
                raise ValueError("hf-host requires autobins = false and default-run = harflow-ctl")
    for folder in [root / "crates", root / "tools"]:
        for path in folder.rglob("*.rs"):
            count = sum(bool(line.strip()) and not line.strip().startswith("//") for line in path.read_text(encoding="utf-8").splitlines())
            if count > 400:
                raise ValueError(f"File exceeds 400 substantive lines: {path}")
    check_sys_dependencies(packages, root)
    check_rustc_config(root)
    check_unsafe_sources(root)
    check_sys_references(root)
    check_ctl_sources(root)

def main():
    metadata = json.loads(subprocess.check_output(["cargo", "metadata", "--locked", "--format-version", "1"], cwd=ROOT, encoding="utf-8"))
    validate(metadata, ROOT)
    subprocess.run(["cargo", "run", "--locked", "--quiet", "-p", "hf-architecture", "--", str(ROOT / "crates/hf-domain")], cwd=ROOT, check=True)

if __name__ == "__main__":
    try:
        main()
    except (ValueError, subprocess.CalledProcessError) as error:
        print(error, file=sys.stderr)
        sys.exit(1)
