//! Optional Statistics derivative. A writer pins builds to one authoritative source stamp.
mod ordered;
mod ordered_read;
pub use ordered_read::StatisticsIndexView;
mod ordered_schema;
mod schema;
pub use ordered::{StatisticsIndexKey, StatisticsIndexPage, StatisticsIndexRow};

use crate::{Error, Result, Sha256Digest, Store, TaskSnapshot, write_tx::Publish};
use hf_application::owner_runtime::DigestPort;
use rusqlite::{Connection, OptionalExtension};
use std::time::Instant;

/// Maximum size before applying the store/session's own byte budget.
pub const STATISTICS_INDEX_MAX_BYTES: usize = 8 * 1024 * 1024;
const VERSION: i64 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatisticsSourceStamp {
    generation: String,
    physical: [u64; 4],
    epoch: String,
    revision: i64,
    watch: bool,
}

impl StatisticsSourceStamp {
    pub fn generation(&self) -> &str {
        &self.generation
    }

    pub fn epoch(&self) -> &str {
        &self.epoch
    }

    pub fn revision(&self) -> i64 {
        self.revision
    }

    fn stored_epoch(&self) -> String {
        if self.watch {
            format!("watch:{}", self.epoch)
        } else {
            self.epoch.clone()
        }
    }

    fn digest(&self, bytes: &[u8]) -> String {
        Sha256Digest
            .digest_parts(&[
                if self.watch {
                    b"harflow.statistics.watch.v1"
                } else {
                    b"harflow.statistics.index.v1"
                },
                self.generation.as_bytes(),
                self.epoch.as_bytes(),
                &self.physical[0].to_be_bytes(),
                &self.physical[1].to_be_bytes(),
                &self.physical[2].to_be_bytes(),
                &self.physical[3].to_be_bytes(),
                &self.revision.to_be_bytes(),
                bytes,
            ])
            .as_str()
            .to_owned()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatisticsIndexPublish {
    Published,
    Stale,
}

fn source_stamp(
    db: &Connection,
    generation: &str,
    physical: [u64; 4],
) -> Result<Option<StatisticsSourceStamp>> {
    if !schema::enabled(db)? {
        return Ok(None);
    }
    read_stamp(db, generation, physical).map(Some)
}

fn read_stamp(
    db: &Connection,
    generation: &str,
    physical: [u64; 4],
) -> Result<StatisticsSourceStamp> {
    let row = db
        .query_row(
            "SELECT CASE WHEN typeof(epoch)='text' AND length(CAST(epoch AS BLOB))=32 THEN epoch END,
                    CASE WHEN typeof(revision)='integer' THEN revision END
             FROM main.statistics_index_source WHERE singleton=1",
            [],
            |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<i64>>(1)?)),
        )
        .optional()?;
    let Some((Some(epoch), Some(revision))) = row else {
        return Err(Error::StatisticsIndexUnavailable);
    };
    if revision < 1
        || !epoch
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(Error::StatisticsIndexUnavailable);
    }
    Ok(StatisticsSourceStamp {
        generation: generation.to_owned(),
        physical,
        epoch,
        revision,
        watch: false,
    })
}

fn ordered_source_stamp(
    db: &Connection,
    generation: &str,
    physical: [u64; 4],
) -> Result<Option<StatisticsSourceStamp>> {
    let Some((epoch, _)) = crate::task_read::dataset_optional(db)? else {
        return Ok(None);
    };
    let watch_columns: i64 = db.query_row(
        "SELECT count(*) FROM pragma_table_info('task_watch_meta','main')
         WHERE name IN ('singleton','version','revision')",
        [],
        |row| row.get(0),
    )?;
    if watch_columns != 3 {
        return Err(Error::TaskWatchUnavailable);
    }
    let revision = crate::watch_meta::revision(db)?;
    Ok(Some(StatisticsSourceStamp {
        generation: generation.to_owned(),
        physical,
        epoch,
        revision,
        watch: true,
    }))
}

impl Store {
    /// Install the optional component in a single admitted commit. Repeated
    /// calls on an enabled component leave its stamp and commit sequence unchanged.
    /// An incomplete installation must be treated as unavailable.
    pub fn enable_statistics_index(&self, deadline: Instant) -> Result<StatisticsSourceStamp> {
        let generation = &self.identity().generation;
        let physical = self.binding.physical_source()?;
        let mut existing = None;
        let installed = self.write_unless(deadline, Publish::Nothing, None, |tx| {
            existing = source_stamp(tx, generation, physical)?;
            if existing.is_some() {
                return Ok(None);
            }
            schema::install(tx)?;
            read_stamp(tx, generation, physical).map(Some)
        })?;
        installed
            .or(existing)
            .ok_or(Error::StatisticsIndexUnavailable)
    }

    /// Replace the derivative only if the source revision is still current inside
    /// the writer transaction. The payload codec is a separate, future concern.
    pub fn publish_statistics_index(
        &self,
        stamp: &StatisticsSourceStamp,
        bytes: &[u8],
        deadline: Instant,
    ) -> Result<StatisticsIndexPublish> {
        let generation = &self.identity().generation;
        let physical = self.binding.physical_source()?;
        if stamp.generation != *generation || stamp.physical != physical {
            return Err(Error::StaleOwnership);
        }
        if bytes.is_empty() || bytes.len() > STATISTICS_INDEX_MAX_BYTES {
            return Err(Error::LimitExceeded);
        }
        self.check_bounds(1, bytes.len())?;
        let digest = stamp.digest(bytes);
        let published = self.write_unless(deadline, Publish::Nothing, None, |tx| {
            if source_stamp(tx, generation, physical)?.as_ref() != Some(stamp) {
                return Ok(None);
            }
            tx.execute(
                "INSERT INTO main.statistics_index_payload(singleton,epoch,revision,version,digest,payload)
                 VALUES(1,?1,?2,?3,?4,?5) ON CONFLICT(singleton) DO UPDATE SET
                 epoch=excluded.epoch,revision=excluded.revision,version=excluded.version,
                 digest=excluded.digest,payload=excluded.payload",
                (&stamp.epoch, stamp.revision, VERSION, &digest, bytes),
            )?;
            Ok(Some(()))
        })?;
        Ok(if published.is_some() {
            StatisticsIndexPublish::Published
        } else {
            StatisticsIndexPublish::Stale
        })
    }
}

impl TaskSnapshot<'_> {
    /// Capture the existing task-watch revision and qualified dataset generation.
    /// This read installs no optional component or invalidation triggers.
    pub fn statistics_ordered_source_stamp(&self) -> Result<Option<StatisticsSourceStamp>> {
        self.step()?;
        let Some(binding) = self.context.binding else {
            return Ok(None);
        };
        ordered_source_stamp(
            self.db,
            &self.context.identity.generation,
            binding.physical_source()?,
        )
    }

    /// Capture this stamp alongside the authoritative input facts, inside the same snapshot.
    pub fn statistics_source_stamp(&self) -> Result<Option<StatisticsSourceStamp>> {
        self.step()?;
        let Some(binding) = self.context.binding else {
            return Ok(None);
        };
        source_stamp(
            self.db,
            &self.context.identity.generation,
            binding.physical_source()?,
        )
    }

    /// Load only current v1 data. Absence, a stale derivative, an unsupported codec,
    /// or a payload exceeding this session's budget leaves the ordinary read path available.
    pub fn statistics_index(&self) -> Result<Option<Vec<u8>>> {
        let Some(stamp) = self.statistics_source_stamp()? else {
            return Ok(None);
        };
        self.step()?;
        let bound = self
            .context
            .limits
            .max_bytes
            .min(STATISTICS_INDEX_MAX_BYTES);
        if self.context.limits.max_rows == 0 || bound == 0 {
            return Ok(None);
        }
        let row = self
            .db
            .query_row(
                "SELECT CASE WHEN typeof(digest)='text' AND length(CAST(digest AS BLOB))=64 THEN digest END,
                        CASE WHEN typeof(payload)='blob' AND length(payload) BETWEEN 1 AND ?4 THEN payload END
                 FROM main.statistics_index_payload
                 WHERE singleton=1 AND epoch=?1 AND revision=?2 AND version=?3",
                (&stamp.epoch, stamp.revision, VERSION, bound as i64),
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<Vec<u8>>>(1)?)),
            )
            .optional()?;
        match row {
            Some((Some(digest), Some(payload))) if stamp.digest(&payload) == digest => {
                Ok(Some(payload))
            }
            Some((_, Some(_))) => Err(Error::StatisticsIndexUnavailable),
            _ => Ok(None),
        }
    }
}
