//! Reporting-only sampled process evidence. No containment or lifecycle authority.
use crate::process::ProcessIdentity;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SurvivorSample {
    pub identity: ProcessIdentity,
    pub ppid: u32,
    pub zombie: bool,
    /// Actual observation time, in microseconds since the Unix epoch.
    pub at: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SurvivorAttribution {
    pub name: String,
    /// Leaf-to-root order, including the exact recorded root.
    pub before: Vec<SurvivorSample>,
    pub after: Vec<SurvivorSample>,
}

/// How an attributed process was tied to the original child. Only sampled ancestry exists.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AttributionBasis {
    SampledAncestry,
}

impl AttributionBasis {
    pub const fn code(self) -> &'static str {
        match self {
            Self::SampledAncestry => "sampled_ancestry",
        }
    }
}

/// Why a report's coverage is unknown. Codes are ordered by code point in `ALL`.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum CoverageReason {
    BindingUnavailable,
    CollectionIncomplete,
    CollectionTruncated,
    EvidenceUnavailable,
    FinalScanNotRecorded,
    RefreshIncomplete,
    RootExitedUnattributable,
    SamplingInterval,
}

impl CoverageReason {
    /// Every value, sorted by code point of its code.
    pub const ALL: [Self; 8] = [
        Self::BindingUnavailable,
        Self::CollectionIncomplete,
        Self::CollectionTruncated,
        Self::EvidenceUnavailable,
        Self::FinalScanNotRecorded,
        Self::RefreshIncomplete,
        Self::RootExitedUnattributable,
        Self::SamplingInterval,
    ];

    pub const fn code(self) -> &'static str {
        match self {
            Self::BindingUnavailable => "binding_unavailable",
            Self::CollectionIncomplete => "collection_incomplete",
            Self::CollectionTruncated => "collection_truncated",
            Self::EvidenceUnavailable => "evidence_unavailable",
            Self::FinalScanNotRecorded => "final_scan_not_recorded",
            Self::RefreshIncomplete => "refresh_incomplete",
            Self::RootExitedUnattributable => "root_exited_unattributable",
            Self::SamplingInterval => "sampling_interval",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|reason| reason.code() == code)
    }
}

/// The owner's marker that it saw the original child exit. It attributes no process.
/// Both stamps are epoch microseconds on the observation clock.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FinalScan {
    pub at: u64,
    pub sequence: u64,
}

/// The durable binding of a task to its spawned original child and attempt.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReportingContext {
    /// The task status read in the same snapshot as the binding.
    pub status: String,
    /// The attempt; it is the report generation.
    pub attempt: String,
    pub child: ProcessIdentity,
    /// The stored evidence archive for this binding. An empty vector marks stored
    /// evidence that does not belong to the binding or cannot be read.
    pub evidence: Option<Vec<u8>>,
}

/// What a snapshot knows about the process binding of one task.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReportingBinding {
    /// No current-generation binding exists (never spawned, legacy rows, another generation).
    Absent,
    /// A binding row exists but its identity or attempt cannot be trusted.
    Damaged,
    Bound(ReportingContext),
}
