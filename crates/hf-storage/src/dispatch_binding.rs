//! Optional historical dispatcher evidence, bounded independently of task selection.
use crate::{Result, snapshot::TaskSnapshot};
use hf_domain::{ctl::task_rows::DispatchBinding, ownership::Id, task_read::TaskId};
use rusqlite::OptionalExtension;

const MAX_TASKS: usize = 128;
const MAX_BYTES: usize = 256 * 1024;
const PAYLOAD_BYTES: usize = 16 * 1024;

#[derive(Default)]
pub(crate) struct DispatchCache {
    entries: Vec<(TaskId, Option<DispatchBinding>)>,
    bytes: usize,
}

impl TaskSnapshot<'_> {
    /// Call only after admission and visible membership are fixed. Repeated related rows
    /// share the same snapshot cache; neither lookahead nor task prompt is loaded here.
    pub fn dispatch_binding(&self, id: &TaskId) -> Result<Option<DispatchBinding>> {
        let mut cache = self.dispatch_cache.borrow_mut();
        if let Some((_, binding)) = cache.entries.iter().find(|(key, _)| key == id) {
            return Ok(binding.clone());
        }
        if cache.entries.len() >= MAX_TASKS {
            return Ok(None);
        }
        self.step()?;
        let binding = self.read_dispatch_binding(id, &mut cache.bytes)?;
        cache.entries.push((id.clone(), binding.clone()));
        Ok(binding)
    }

    fn read_dispatch_binding(
        &self,
        id: &TaskId,
        bytes: &mut usize,
    ) -> Result<Option<DispatchBinding>> {
        // Every optional text is bounded and canonical before it can be copied. Historical
        // released records qualify here; the live owner/fencing query is unchanged.
        let valid_id = |column: &str| {
            format!(
                "typeof({column})='text' AND length(CAST({column} AS BLOB))=32 AND length({column})=32 AND {column} NOT GLOB '*[^0-9a-f]*'"
            )
        };
        let ids = [
            "o.operation",
            "o.session",
            "o.reservation",
            "o.attempt",
            "o.generation",
        ]
        .map(valid_id)
        .join(" AND ");
        let from = format!(
            "FROM lifecycle_records l JOIN ownership_records o ON o.operation=l.operation AND o.attempt=l.attempt AND o.generation=l.generation JOIN lifecycle_intents i ON i.task=l.task AND i.preparation_digest=o.digest WHERE l.task=?1 AND l.generation=?2 AND {ids} AND typeof(o.digest)='text' AND length(CAST(o.digest AS BLOB))=64 AND length(o.digest)=64 AND o.digest NOT GLOB '*[^0-9a-f]*' AND typeof(o.payload)='blob'"
        );
        let length: Option<i64> = self
            .db
            .query_row(
                &format!("SELECT length(o.payload) {from}"),
                rusqlite::params![id.as_str(), self.context.identity.generation],
                |r| r.get(0),
            )
            .optional()?;
        let Some(length) = length
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| *n <= PAYLOAD_BYTES && *bytes + *n <= MAX_BYTES)
        else {
            return Ok(None);
        };
        *bytes += length;
        self.step()?;
        let operation: String = self.db.query_row(
            &format!("SELECT o.operation {from}"),
            rusqlite::params![id.as_str(), self.context.identity.generation],
            |r| r.get(0),
        )?;
        let Ok(operation) = Id::new(operation) else {
            return Ok(None);
        };
        let snapshot = match crate::ownership_read::load_context(self.context, self.db, &operation)
        {
            Ok(snapshot) => snapshot,
            Err(crate::Error::InvalidOwnership | crate::Error::LimitExceeded) => None,
            Err(crate::Error::Sqlite(
                rusqlite::Error::FromSqlConversionFailure(..)
                | rusqlite::Error::InvalidColumnType(..),
            )) => None,
            Err(error) => return Err(error),
        };
        Ok(snapshot.map(|snapshot| DispatchBinding {
            task: id.clone(),
            request: snapshot.request,
        }))
    }
}
