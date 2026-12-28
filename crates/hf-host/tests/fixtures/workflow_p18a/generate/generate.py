"""Run with Python 3.12 -I; arguments: HarflowMCP, site-packages, output."""
import io
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile

PIN = "3ce4b9d9f69b3ce6ac6320af549868942eb302ac"


def main():
    checkout, packages, output = map(lambda arg: Path(arg).resolve(), sys.argv[1:])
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
                        Path(__file__).with_name("corpus.py"), source / "src", site,
                        output, PIN, tree], env=env, check=True)


if __name__ == "__main__":
    main()
