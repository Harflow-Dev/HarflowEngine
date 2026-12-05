"""Fixed artifact namespaces derived only from the admitted private binding."""
from dataclasses import dataclass

from .held_writer_private_claim import Binding, _binding
from .held_writer_lane_proof import MAX_PAYLOAD
from .held_writer_evidence_commitment import MAX_COMMITMENT
from .held_writer_creation_enrollment_wire import MAX_BYTES as MAX_CREATION
from .held_writer_guardian_transport_codec import MAX_BYTES as MAX_GUARDIAN
from .held_writer_private_claim_verify import require


@dataclass(frozen=True)
class ArtifactSpec:
    role: str
    scope: str
    leaf: str
    cap: int
    existing: bool = False


def layout(binding):
    require(type(binding) is Binding, 'original private binding')
    _binding(binding)
    specs = (
        ArtifactSpec('lane_proof', 'parent', 'held-lane-proof.json', MAX_PAYLOAD),
        ArtifactSpec('commitment', 'parent', 'held-evidence-commitment.json', MAX_COMMITMENT),
        ArtifactSpec('adoption', 'parent', 'held-evidence-adoption.json', 4096),
        ArtifactSpec('pre_effect_evidence', 'parent', 'held-pre-effect-evidence.json', 65536),
        ArtifactSpec('claim', 'parent', binding.claim_name, 8192, True),
        ArtifactSpec('creation', 'recorder', 'held-creation-enrollment.json', MAX_CREATION),
        ArtifactSpec('guardian_transport', 'recorder', 'held-guardian-transport.json', MAX_GUARDIAN, True),
        ArtifactSpec('collector_evidence', 'recorder', 'held-collector-evidence.json', 16777216),
        ArtifactSpec('sampler_evidence', 'recorder', 'held-sampler-evidence.json', 16777216),
        ArtifactSpec('case_marker', 'case', '.d16-case', 32, True),
        ArtifactSpec('case_spec', 'case', 'spec.json', 16384, True),
        ArtifactSpec('ready', 'case', 'held-ready.json', 16384, True),
        ArtifactSpec('final', 'recorder', 'held-final.json', 16384, True),
        ArtifactSpec('retained', 'recorder', 'held-retained.json', 33554432, True),
    )
    require(len({(s.scope, s.leaf) for s in specs}) == len(specs), 'distinct fixed leaves')
    return specs
