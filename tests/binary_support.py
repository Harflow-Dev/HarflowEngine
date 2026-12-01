"""Strict caller-selected executable paths for black-box test provenance."""

import os
from pathlib import Path


def qualification_lane():
    """Match the existing fault-hook qualification gate's environment truthiness."""
    return bool(os.environ.get("HF_S2_LANE"))


def executable_path(value, label):
    """Resolve an explicitly supplied absolute path to a regular executable file."""
    if not value or not Path(value).is_absolute():
        raise RuntimeError(f"{label} must be a nonempty absolute executable path")
    try:
        path = Path(value).resolve(strict=True)
    except (OSError, RuntimeError, ValueError) as error:
        raise RuntimeError(f"{label} does not resolve to an executable file") from error
    if not path.is_file() or not os.access(path, os.X_OK):
        raise RuntimeError(f"{label} must resolve to a regular executable file")
    return path


def pinned_binary(key):
    """Return a fresh validated pin, requiring it in the qualification lane."""
    if key in os.environ:
        return executable_path(os.environ[key], key)
    if qualification_lane():
        raise RuntimeError(f"{key} is required when HF_S2_LANE is set")
    return None
