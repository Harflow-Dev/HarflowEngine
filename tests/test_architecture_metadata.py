import unittest
from pathlib import Path

from architecture_metadata_support import (
    ARCHITECTURE, BINS, EDGES, SYS_LINUX_SPAWN, validate, ArchitectureMetadataFixture,
)


class ArchitectureMetadataTests(ArchitectureMetadataFixture):
    def test_sys_guard_pins_both_reviewed_unsafe_boundaries(self):
        ARCHITECTURE.check_unsafe_sources(self.root)

        linux = self.root / "crates/hf-sys/src/linux_spawn.rs"
        linux.write_text(SYS_LINUX_SPAWN.replace("call()", "call() }\nlet second = unsafe { call()"), encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "exactly one unsafe block per pinned boundary"):
            ARCHITECTURE.check_unsafe_sources(self.root)

    def test_sys_guard_rejects_unsafe_boundary_path_drift(self):
        linux = self.root / "crates/hf-sys/src/linux_spawn.rs"
        linux.rename(linux.with_name("spawn.rs"))
        with self.assertRaisesRegex(ValueError, "boundary files drifted"):
            ARCHITECTURE.check_unsafe_sources(self.root)

    def test_sys_dependencies_are_scoped_to_macos_and_linux_gnu(self):
        target = 'cfg(any(target_os = "macos", all(target_os = "linux", target_env = "gnu")))'
        sys = next(package for package in self.packages if package["name"] == "hf-sys")
        platform = next(package for package in self.packages if package["name"] == "hf-platform")
        sys["dependencies"] = [{
            "name": "libc", "req": "=0.2.191", "source": "registry+https://github.com/rust-lang/crates.io-index",
            "uses_default_features": False, "features": [], "optional": False, "target": target, "rename": None,
        }]
        platform["dependencies"] = [{
            "name": "hf-sys", "source": None, "req": "*", "path": str(self.root / "crates/hf-sys"),
            "uses_default_features": True, "features": [], "optional": False, "target": target, "rename": None,
        }]
        ARCHITECTURE.check_sys_dependencies([sys, platform], self.root)

        sys["dependencies"][0]["target"] = 'cfg(target_os = "macos")'
        with self.assertRaisesRegex(ValueError, "macOS/Linux GNU policy"):
            ARCHITECTURE.check_sys_dependencies([sys, platform], self.root)

    def test_accepts_inventory_with_approved_dependencies_and_lint_inheritance(self):
        self.packages[1]["dependencies"].append({"name": "hf-domain", "kind": None})
        validate(self.metadata, self.root)

    def test_rejects_unapproved_or_non_normal_dependency_edges(self):
        for dependency in ({"name": "std", "kind": None}, {"name": "hf-domain", "kind": "dev"}):
            with self.subTest(dependency=dependency):
                self.packages[0]["dependencies"] = [dependency]
                with self.assertRaisesRegex(ValueError, "Forbidden dependency"):
                    validate(self.metadata, self.root)

    def test_storage_allows_only_exact_bundled_rusqlite_dependency(self):
        storage = next(package for package in self.packages if package["name"] == "hf-storage")
        storage["dependencies"].append({
            "name": "rusqlite", "kind": None, "req": "=0.41.1",
            "uses_default_features": False, "features": ["bundled"],
            "optional": False, "target": None, "rename": None,
        })
        validate(self.metadata, self.root)

    def test_storage_allows_only_exact_storage_owned_sha256_dependency(self):
        storage = next(package for package in self.packages if package["name"] == "hf-storage")
        reviewed = {
            "name": "sha2", "kind": None, "req": "=0.10.9",
            "uses_default_features": False, "features": [],
            "optional": False, "target": None, "rename": None,
        }
        storage["dependencies"] = [reviewed]
        validate(self.metadata, self.root)

        for owner in ("hf-domain", "hf-application", "hf-contracts", "hf-backends", "hf-platform", "hf-interfaces", "hf-host", "hf-architecture"):
            package = next(item for item in self.packages if item["name"] == owner)
            package["dependencies"] = [reviewed]
            with self.subTest(owner=owner), self.assertRaisesRegex(ValueError, "Forbidden dependency"):
                validate(self.metadata, self.root)
            package["dependencies"] = []

        for change in (
            {"req": "0.10.9"}, {"req": "=0.10.8"},
            {"uses_default_features": True}, {"features": ["std"]},
            {"features": ["compress"]}, {"kind": "dev"},
            {"kind": "build"}, {"optional": True},
            {"target": 'cfg(unix)'}, {"rename": "digest"},
        ):
            storage["dependencies"] = [{**reviewed, **change}]
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, "sha2"):
                validate(self.metadata, self.root)

    def test_rejects_rusqlite_outside_storage_or_with_unreviewed_features(self):
        storage = next(package for package in self.packages if package["name"] == "hf-storage")
        reviewed = {
            "name": "rusqlite", "kind": None, "req": "=0.41.1",
            "uses_default_features": False, "features": ["bundled"],
            "optional": False, "target": None, "rename": None,
        }
        for owner in ("hf-domain", "hf-application", "hf-backends", "hf-platform", "hf-host"):
            package = next(item for item in self.packages if item["name"] == owner)
            package["dependencies"] = [reviewed]
            with self.subTest(owner=owner), self.assertRaisesRegex(ValueError, "Forbidden dependency"):
                validate(self.metadata, self.root)
            package["dependencies"] = []

        for change in (
            {"req": "0.41.1"},
            {"uses_default_features": True},
            {"features": ["bundled", "backup"]},
            {"kind": "dev"},
            {"optional": True},
            {"target": "cfg(unix)"},
            {"rename": "sqlite"},
        ):
            dependency = {**reviewed, **change}
            storage["dependencies"] = [dependency]
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, "rusqlite"):
                validate(self.metadata, self.root)

    def test_interfaces_allows_only_exact_std_only_serde_json(self):
        interfaces = next(package for package in self.packages if package["name"] == "hf-interfaces")
        reviewed = {
            "name": "serde_json", "kind": None, "req": "=1.0.154",
            "uses_default_features": False, "features": ["std"],
            "optional": False, "target": None, "rename": None,
        }
        interfaces["dependencies"] = [reviewed]
        validate(self.metadata, self.root)

        for owner in ("hf-domain", "hf-application", "hf-storage", "hf-backends", "hf-platform", "hf-host"):
            package = next(item for item in self.packages if item["name"] == owner)
            package["dependencies"] = [reviewed]
            with self.subTest(owner=owner), self.assertRaisesRegex(ValueError, "Forbidden dependency"):
                validate(self.metadata, self.root)
            package["dependencies"] = []

        for change in (
            {"req": "1.0.154"},
            {"uses_default_features": True},
            {"features": ["std", "preserve_order"]},
            {"optional": True},
            {"target": "cfg(unix)"},
            {"rename": "json"},
        ):
            interfaces["dependencies"] = [{**reviewed, **change}]
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, "serde_json"):
                validate(self.metadata, self.root)

        for kind in ("dev", "build"):
            interfaces["dependencies"] = [{**reviewed, "kind": kind}]
            with self.subTest(kind=kind), self.assertRaisesRegex(ValueError, "Forbidden dependency"):
                validate(self.metadata, self.root)

    def test_interfaces_allows_only_exact_alloc_only_base64_dependency(self):
        interfaces = next(package for package in self.packages if package["name"] == "hf-interfaces")
        reviewed = {
            "name": "base64", "kind": None, "req": "=0.22.1",
            "uses_default_features": False, "features": ["alloc"],
            "optional": False, "target": None, "rename": None,
        }
        interfaces["dependencies"] = [reviewed]
        validate(self.metadata, self.root)

        for owner in ("hf-domain", "hf-application", "hf-storage", "hf-backends", "hf-platform", "hf-host"):
            package = next(item for item in self.packages if item["name"] == owner)
            package["dependencies"] = [reviewed]
            with self.subTest(owner=owner), self.assertRaisesRegex(ValueError, "Forbidden dependency"):
                validate(self.metadata, self.root)
            package["dependencies"] = []

        for change in (
            {"req": "0.22.1"}, {"req": "=0.22.0"},
            {"uses_default_features": True}, {"features": ["alloc", "std"]},
            {"features": []}, {"optional": True}, {"target": 'cfg(unix)'},
            {"rename": "b64"},
        ):
            interfaces["dependencies"] = [{**reviewed, **change}]
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, "base64"):
                validate(self.metadata, self.root)

        for kind in ("dev", "build"):
            interfaces["dependencies"] = [{**reviewed, "kind": kind}]
            with self.subTest(kind=kind), self.assertRaisesRegex(ValueError, "Forbidden dependency"):
                validate(self.metadata, self.root)

    def test_interfaces_allows_only_exact_parse_only_toml_dependency(self):
        interfaces = next(package for package in self.packages if package["name"] == "hf-interfaces")
        reviewed = {
            "name": "toml", "kind": None, "req": "=1.2.3",
            "uses_default_features": False, "features": ["parse"],
            "optional": False, "target": None, "rename": None,
        }
        interfaces["dependencies"] = [reviewed]
        validate(self.metadata, self.root)

        for owner in ("hf-domain", "hf-application", "hf-storage", "hf-backends", "hf-platform", "hf-host"):
            package = next(item for item in self.packages if item["name"] == owner)
            package["dependencies"] = [reviewed]
            with self.subTest(owner=owner), self.assertRaisesRegex(ValueError, "Forbidden dependency"):
                validate(self.metadata, self.root)
            package["dependencies"] = []

        for change in (
            {"req": "1.2.3"}, {"req": "=1.2.2"},
            {"uses_default_features": True}, {"features": ["parse", "display"]},
            {"features": []}, {"optional": True}, {"target": "cfg(unix)"},
            {"rename": "toml_edit"},
        ):
            interfaces["dependencies"] = [{**reviewed, **change}]
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, "toml"):
                validate(self.metadata, self.root)

        for kind in ("dev", "build"):
            interfaces["dependencies"] = [{**reviewed, "kind": kind}]
            with self.subTest(kind=kind), self.assertRaisesRegex(ValueError, "Forbidden dependency"):
                validate(self.metadata, self.root)

    def test_rejects_missing_lint_inheritance_and_domain_build_script(self):
        manifest = Path(self.packages[0]["manifest_path"])
        manifest.write_text("[package]\nname = 'hf-domain'\n", encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "Workspace lint inheritance"):
            validate(self.metadata, self.root)
        manifest.write_text("[lints]\nworkspace = true\n", encoding="utf-8")
        manifest.parent.joinpath("build.rs").write_text("fn main() {}\n", encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "build scripts are forbidden"):
            validate(self.metadata, self.root)

    def test_platform_os_wrappers_require_exact_target_policy(self):
        platform = next(package for package in self.packages if package["name"] == "hf-platform")
        reviewed = {
            "libproc": ("=0.14.11", []),
            "sysctl": ("=0.7.1", []),
            "nix": ("=0.31.3", ["dir", "fs", "poll", "process", "signal", "socket", "user"]),
            "rustix": ("=1.1.5", ["fs", "std"]),
        }
        macos = 'cfg(target_os = "macos")'
        # nix is the one wrapper the portable setup runner uses on every Unix.
        targets = {"nix": "cfg(unix)", "rustix": 'cfg(any(target_os = "macos", target_os = "linux"))'}
        def dependency(name, version, features):
            return {
                "name": name, "kind": None, "req": version,
                "uses_default_features": False, "features": features,
                "optional": False, "target": targets.get(name, macos), "rename": None,
            }
        platform["dependencies"] = [dependency(name, *spec) for name, spec in reviewed.items()]
        validate(self.metadata, self.root)

        for name, (version, features) in reviewed.items():
            accepted = dependency(name, version, features)
            changes = [
                {"req": version.lstrip("=")},
                {"req": "=9.9.9"},
                {"uses_default_features": True},
                {"features": features + ["extra"]},
                {"kind": "dev"},
                {"kind": "build"},
                {"optional": True},
                {"target": macos if name == "nix" else "cfg(unix)"},
                {"target": None},
                {"rename": "renamed"},
            ]
            if name == "nix":
                changes.append({"features": ["fs", "poll", "signal"]})
                changes.append({"features": ["dir", "fs", "poll", "process", "signal", "socket"]})
                changes.append({"features": ["fs", "poll", "process", "signal", "socket", "user"]})
                changes.append({"features": ["dir", "fs", "poll", "process", "signal", "user"]})
            for change in changes:
                platform["dependencies"] = [dict(accepted, **change)]
                with self.subTest(name=name, change=change), self.assertRaisesRegex(ValueError, name):
                    validate(self.metadata, self.root)

            outsider = next(package for package in self.packages if package["name"] == "hf-domain")
            outsider["dependencies"] = [accepted]
            with self.subTest(name=name, owner="hf-domain"), self.assertRaisesRegex(ValueError, "Forbidden dependency"):
                validate(self.metadata, self.root)
            outsider["dependencies"] = []

    def test_rejects_custom_domain_targets_and_oversized_rust_files(self):
        domain = self.packages[0]
        domain["targets"].append({"kind": ["bin"], "src_path": str(self.root / "crates/hf-domain/src/main.rs")})
        with self.assertRaisesRegex(ValueError, "conventional src/lib.rs"):
            validate(self.metadata, self.root)
        domain["targets"].pop()
        oversized = self.root / "crates/hf-domain/src/large.rs"
        oversized.write_text("\n".join(f"let value{index} = {index};" for index in range(401)), encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "400 substantive lines"):
            validate(self.metadata, self.root)

    def test_binary_inventory_is_exact_and_host_cargo_settings_are_required(self):
        host = next(package for package in self.packages if package["name"] == "hf-host")
        extra = {"kind": ["bin"], "name": "extra", "src_path": str(self.root / "crates/hf-host/src/extra.rs")}
        host["targets"].append(extra)
        with self.assertRaisesRegex(ValueError, "Binary inventory changed"):
            validate(self.metadata, self.root)
        host["targets"].remove(extra)
        removed = host["targets"].pop()
        with self.assertRaisesRegex(ValueError, "Binary inventory changed"):
            validate(self.metadata, self.root)
        host["targets"].append({**removed, "src_path": str(self.root / "crates/hf-host/src/other.rs")})
        with self.assertRaisesRegex(ValueError, "Binary inventory changed"):
            validate(self.metadata, self.root)
        host["targets"].pop()
        host["targets"].append(removed)
        validate(self.metadata, self.root)
        manifest = Path(host["manifest_path"])
        for text in ('[package]\ndefault-run = "harflow-ctl"\n', '[package]\nautobins = false\n',
                     '[package]\nautobins = false\ndefault-run = "harflow-engine-scaffold"\n'):
            manifest.write_text(text + "\n[lints]\nworkspace = true\n", encoding="utf-8")
            with self.subTest(text=text), self.assertRaisesRegex(ValueError, "autobins = false"):
                validate(self.metadata, self.root)

    def test_ctl_code_may_not_name_private_fixture_or_storage_machinery(self):
        for tree in ARCHITECTURE.CTL_TREES:
            folder = self.root / tree
            folder.mkdir(parents=True, exist_ok=True)
            for word in ("fixture", "owner_runtime", "st04", "Qualification", "probe", "initialize_fixture"):
                path = folder / "bad.rs"
                path.write_text(f"// uses {word}\n", encoding="utf-8")
                with self.subTest(tree=tree, word=word), self.assertRaisesRegex(ValueError, "ctl code"):
                    validate(self.metadata, self.root)
                path.unlink()
            (folder / "good.rs").write_text("pub fn inspect() {}\n", encoding="utf-8")
        validate(self.metadata, self.root)

    def test_the_contract_key_exemption_covers_only_the_exact_quoted_key(self):
        folder = self.root / ARCHITECTURE.CTL_TREES[0]
        folder.mkdir(parents=True, exist_ok=True)
        self.assertEqual(ARCHITECTURE.CTL_CONTRACT_KEYS, {"time_qualification"})
        path = folder / "keys.rs"
        for text in ('"time_qualification"', 'json!({"time_qualification": 1})',
                     '"time_qualification" "time_qualification"'):
            path.write_text(f"const K: &str = {text};\n", encoding="utf-8")
            with self.subTest(accepted=text):
                validate(self.metadata, self.root)
        for label, text in (
            ("comment", "// the qualification of the time\n"),
            ("comment naming the key", "// time_qualification\n"),
            ("identifier", "fn time_qualification_x() {}\n"),
            ("quoted longer key", 'const K: &str = "time_qualification_x";\n'),
            ("quoted prefixed key", 'const K: &str = "xtime_qualification";\n'),
            ("unquoted", "let time_qualification = 1;\n"),
            ("single quoted", "let k = 'time_qualification';\n"),
            ("quoted key beside an unquoted one", 'let a = "time_qualification"; let b = time_qualification;\n'),
        ):
            path.write_text(text, encoding="utf-8")
            with self.subTest(rejected=label), self.assertRaisesRegex(ValueError, "ctl code"):
                validate(self.metadata, self.root)
        path.unlink()

    def test_ctl_module_roots_are_scanned(self):
        for relative in ARCHITECTURE.CTL_ROOTS:
            path = self.root / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("pub mod fixture;\n", encoding="utf-8")
            with self.subTest(root=relative), self.assertRaisesRegex(ValueError, "ctl code"):
                validate(self.metadata, self.root)
            path.write_text("pub mod state;\n", encoding="utf-8")
        validate(self.metadata, self.root)

    def test_ctl_code_may_not_redirect_modules_or_include_files(self):
        folder = self.root / ARCHITECTURE.CTL_TREES[0]
        folder.mkdir(parents=True, exist_ok=True)
        for text in ('#[path = "../x.rs"]\nmod x;\n', '# [ path = "x.rs" ] mod x;', 'const A: &str = include_str!("x");',
                     'include!("x.rs");', 'include_bytes! ("x")'):
            path = folder / "redirect.rs"
            path.write_text(text, encoding="utf-8")
            with self.subTest(text=text), self.assertRaisesRegex(ValueError, "redirection or file inclusion"):
                validate(self.metadata, self.root)
            path.unlink()
        (folder / "ok.rs").write_text("// a path of its own\npub fn include_all() {}\n", encoding="utf-8")
        validate(self.metadata, self.root)

    def test_host_ctl_storage_paths_are_allowlisted(self):
        folder = self.root / ARCHITECTURE.HOST_CTL_TREE
        folder.mkdir(parents=True, exist_ok=True)
        path = folder / "services.rs"
        path.write_text("let a = hf_storage::SCHEMA_VERSION; let b = hf_storage :: APPLICATION_ID;\n", encoding="utf-8")
        validate(self.metadata, self.root)
        path.write_text(
            "use hf_storage::ReadSession; use hf_storage::Limits; use hf_storage::Error; "
            "use hf_storage::ReadRefusal; use hf_storage::TaskSnapshot;\n", encoding="utf-8")
        validate(self.metadata, self.root)
        for text in ("hf_storage::Store::open(x)", "use hf_storage::{SCHEMA_VERSION};", "use hf_storage;",
                     "hf_storage::SCHEMA_VERSION_EXTRA", "let s = hf_storage::TaskFixture::new();",
                     "hf_storage::ReadSessionExtra", "hf_storage::Store", "hf_storage::RecoveryReadSession"):
            path.write_text(text, encoding="utf-8")
            with self.subTest(text=text), self.assertRaises(ValueError):
                validate(self.metadata, self.root)


if __name__ == "__main__":
    unittest.main()
