//! Read-only, window-independent statistics facts and their qualified outcomes.
use super::{
    Diagnostic, FINISHED_STATUSES, QualifiedStatistics, StatFacts, StatItem, StatSource,
    finished_span, item, micros_to_seconds,
};
use std::collections::BTreeSet;

/// Classification in projection precedence: status, ancestry, then completion span.
#[derive(Clone, Debug, PartialEq)]
pub enum StatOutcome {
    NonTerminal,
    UnknownAncestry,
    InvalidCompletion,
    Ready(Box<StatItem>),
}

/// One valid task from a qualified snapshot. Its ancestor closure may name missing tasks.
#[derive(Clone, Debug, PartialEq)]
pub struct QualifiedStatFacts<'a> {
    pub facts: &'a StatFacts,
    /// Exact projection seconds, including its rounding, for ordering and window predicates.
    pub start_seconds: f64,
    pub outcome: StatOutcome,
    ancestors: Option<&'a BTreeSet<String>>,
}

impl QualifiedStatFacts<'_> {
    /// The linked ancestor closure computed by the analysis, in sorted id order.
    pub fn linked_ancestors(&self) -> impl Iterator<Item = &str> {
        self.ancestors.into_iter().flatten().map(String::as_str)
    }
}

pub(super) enum Classification {
    NonTerminal,
    UnknownAncestry,
    InvalidCompletion,
    Ready(f64, f64),
}

impl QualifiedStatistics<'_> {
    pub(super) fn completion(&self, facts: &StatFacts) -> Classification {
        if !FINISHED_STATUSES.contains(&facts.status.as_str()) {
            Classification::NonTerminal
        } else if self.unknown.contains(facts.id.as_str()) {
            Classification::UnknownAncestry
        } else if let Some((start, end)) = finished_span(facts) {
            Classification::Ready(start, end)
        } else {
            Classification::InvalidCompletion
        }
    }

    /// Every valid task in id order. Outcomes are built lazily, without another ancestry walk.
    pub fn facts(&self) -> impl Iterator<Item = QualifiedStatFacts<'_>> {
        self.ordered.iter().map(|facts| QualifiedStatFacts {
            facts,
            start_seconds: micros_to_seconds(facts.started_at_us),
            outcome: match self.completion(facts) {
                Classification::NonTerminal => StatOutcome::NonTerminal,
                Classification::UnknownAncestry => StatOutcome::UnknownAncestry,
                Classification::InvalidCompletion => StatOutcome::InvalidCompletion,
                Classification::Ready(start, end) => {
                    StatOutcome::Ready(Box::new(item(facts, start, end)))
                }
            },
            ancestors: self.ancestry.get(facts.id.as_str()),
        })
    }

    /// Scoped ancestry issues in analysis order, without a page limit.
    pub fn ancestry_issues(&self) -> impl Iterator<Item = (&[String], &Diagnostic)> {
        self.issues
            .iter()
            .map(|(scope, diagnostic)| (scope.as_slice(), diagnostic))
    }

    /// Global unreadable-source diagnostics in source order, separate from scoped issues.
    pub fn unreadable_diagnostics(&self) -> impl Iterator<Item = Diagnostic> + '_ {
        self.sources.iter().filter_map(|source| match source {
            StatSource::Unreadable { id, code } => Some(unreadable_diagnostic(id, code)),
            StatSource::Task(_) => None,
        })
    }
}

pub(super) fn unreadable_diagnostic(id: &str, code: &str) -> Diagnostic {
    let mut message = String::from("task:");
    message.push_str(id);
    Diagnostic::new(code, &message)
}
