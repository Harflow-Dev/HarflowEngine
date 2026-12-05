"""Legacy mounted dispatch over shared read-only lifecycle predicates."""
from pathlib import Path
from .held_output_capture_core import (
    CAP, PublicationPending, _open, file_identity, snapshot, _unsigned, _process, _witness, decode_observation, _metadata, _lifecycle_row, _record, _checkpoint,
)


def checkpoint(base, binding, roles, previous=None, mounted_layout=None):
    base = Path(base)
    if mounted_layout is not None:
        from .mounted_layout import layout_checkpoint
        layout_checkpoint(base, mounted_layout)
    result = _checkpoint(base, binding, roles, previous, mounted_layout)
    if mounted_layout is not None:
        layout_checkpoint(base, mounted_layout)
    return result
