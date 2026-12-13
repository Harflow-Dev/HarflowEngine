"""Vendored Rust test fixtures match their provenance and no source reaches outside the repository."""

import hashlib
import json
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

TOKEN = re.compile(r"\binclude_(?:str|bytes)\b")
ACCEPTED = re.compile(
    r"""!\(\s*(?:"(?P<plain>(?:[^"\\]|\\.)*)"|r(?P<hashes>\#*)"(?P<raw>.*?)"(?P=hashes))\s*,?\s*\)""",
    re.DOTALL,
)


def scan_includes(text):
    """Return ([(offset, literal)], [offset of unsupported include forms])."""
    literals = []
    unsupported = []
    for token in TOKEN.finditer(text):
        accepted = ACCEPTED.match(text, token.end())
        if accepted is None:
            unsupported.append(token.start())
        elif accepted.group("plain") is not None and "\\" in accepted.group("plain"):
            unsupported.append(token.start())
        elif accepted.group("plain") is not None:
            literals.append((token.start(), accepted.group("plain")))
        else:
            literals.append((token.start(), accepted.group("raw")))
    return literals, unsupported


def rust_sources():
    for top in ("crates", "tools"):
        base = ROOT / top
        if not base.is_dir():
            continue
        for path in sorted(base.rglob("*.rs")):
            if "target" in path.relative_to(ROOT).parts:
                continue
            yield path


class VendoredFixtureTests(unittest.TestCase):
    def test_provenance_files_match_vendored_bytes(self):
        manifests = []
        for path in sorted(ROOT.glob("crates/*/tests/fixtures/**/PROVENANCE.json")):
            data = json.loads(path.read_text(encoding="utf-8"))
            if isinstance(data.get("files"), list):
                manifests.append((path, data))
        self.assertTrue(manifests, "no PROVENANCE.json with a files list found")
        for path, data in manifests:
            for entry in data["files"]:
                target = path.parent / entry["file"]
                self.assertTrue(target.is_file(), f"{target} is missing")
                content = target.read_bytes()
                self.assertEqual(len(content), entry["bytes"], f"{target} byte length")
                self.assertEqual(
                    hashlib.sha256(content).hexdigest(), entry["sha256"], f"{target} sha256"
                )

    def test_include_macros_stay_inside_repository(self):
        offenders = []
        for source in rust_sources():
            text = source.read_text(encoding="utf-8")
            literals, unsupported = scan_includes(text)
            for offset in unsupported:
                line = text.count("\n", 0, offset) + 1
                offenders.append(f"{source.relative_to(ROOT)}:{line}: unsupported include form")
            for offset, literal in literals:
                line = text.count("\n", 0, offset) + 1
                resolved = (source.parent / literal).resolve()
                where = f"{source.relative_to(ROOT)}:{line}: {literal}"
                if not resolved.is_relative_to(ROOT):
                    offenders.append(f"{where} (outside repository)")
                elif not resolved.exists():
                    offenders.append(f"{where} (missing)")
        self.assertEqual(offenders, [], "include paths must stay inside the repository")

    def test_scanner_fails_closed_on_synthetic_cases(self):
        literals, unsupported = scan_includes('include_str!(\n    "a/b.txt",\n)')
        self.assertEqual(([lit for _, lit in literals], unsupported), (["a/b.txt"], []))
        literals, unsupported = scan_includes('include_bytes!(r#"c/d"e.bin"#)')
        self.assertEqual(([lit for _, lit in literals], unsupported), (['c/d"e.bin'], []))
        for text in (
            'include_str!{"a.txt"}',
            'include_str!["a.txt"]',
            'include_str !("a.txt")',
            'include_str/**/!("../../../../outside")',
            'include_str/*x*/ !("a.txt")',
            'include_str ! ("a.txt")',
            'include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/a.txt"))',
            'include_str!(PATH)',
        ):
            literals, unsupported = scan_includes(text)
            self.assertEqual((literals, unsupported), ([], [0]), text)
        literals, unsupported = scan_includes('include_str!("\\x2e\\x2e/a")')
        self.assertEqual((literals, unsupported), ([], [0]))
        old = (
            'include_str!(\n    "../../../../HarflowMCP/conformance/claude_fake/'
            'recordings/r02_live_single/stdout.jsonl"\n);'
        )
        literals, unsupported = scan_includes(old)
        self.assertEqual(unsupported, [])
        resolved = (ROOT / "crates/x/tests" / literals[0][1]).resolve()
        self.assertFalse(resolved.is_relative_to(ROOT))


if __name__ == "__main__":
    unittest.main()
