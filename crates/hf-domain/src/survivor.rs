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
