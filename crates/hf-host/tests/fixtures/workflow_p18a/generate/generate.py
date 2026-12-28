"""Run with Python 3.12 -I; arguments: HarflowMCP, site-packages, output, [part].

The default part is `decode`; another part `x` runs `x.py` and writes `x.json`
and `PROVENANCE-x.json`.
"""
import io
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile

PIN = "3ce4b9d9f69b3ce6ac6320af549868942eb302ac"


def main():
    checkout, packages, output = map(lambda arg: Path(arg).resolve(), sys.argv[1:4])
    part = sys.argv[4] if len(sys.argv) > 4 else "decode"
    script = "corpus.py" if part == "decode" else part + ".py"
    with tempfile.TemporaryDirectory(dir=os.environ.get("HARFLOW_SCRATCH")) as temp:
        source = Path(temp) / "source"
        home = Path(temp) / "home"
        home.mkdir()
        archive = subprocess.check_output(["git", "-C", checkout, "archive", PIN])
        with tarfile.open(fileobj=io.BytesIO(archive)) as tree:
            tree.extractall(source, filter="data")
        tree = subprocess.check_output(
            ["git", "-C", checkout, "rev-parse", PIN + "^{tree}"], text=True).strip()
        site = Path(temp) / "site"
        site.mkdir()
        (site / "tomlkit").symlink_to(packages / "tomlkit", target_is_directory=True)
        env = {"HOME": str(home), "PATH": os.defpath,
               "PYTHONHASHSEED": os.environ["PYTHONHASHSEED"]}
        # The isolated launcher ignores PYTHONHASHSEED. The sanitized worker
        # honors it, disables user-site and safe-path injection, and writes no pyc.
        subprocess.run([sys.executable, "-B", "-S", "-s", "-P",
                        Path(__file__).with_name(script), source / "src", site,
                        output, PIN, tree], env=env, check=True)


if __name__ == "__main__":
    main()
