//! Typed storage adapter; no transport or production service admission.
use crate::{
    Error, FreshGrant, Result, Store, connection, conversation, conversation_rows as rows,
    ownership_schema,
};
use hf_application::conversation::{Command, ConversationStorePort};
use hf_domain::{conversation::*, ownership::Id};
use rusqlite::params;
use std::time::Instant;
pub struct ConversationLedger<'a> {
    store: &'a Store,
}
impl Store {
    pub fn conversation_ledger(&self) -> ConversationLedger<'_> {
        ConversationLedger { store: self }
    }
}
impl ConversationStorePort for ConversationLedger<'_> {
    type Error = Error;
    type Grant = FreshGrant;
    type Deadline = Instant;
    fn enroll(&self, e: &Enrollment, deadline: Instant) -> Result<Ledger> {
        conversation::transaction(self.store, deadline, |tx| {
            let expected = rows::binding(self.store, e)?;
            let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM conversation_bindings WHERE conversation=?1 UNION ALL SELECT 1 FROM conversation_ledgers WHERE conversation=?1)", [e.conversation.as_str()], |r| r.get(0))?;
            if exists {
                let (ledger, _) = rows::load(self.store, tx, &e.conversation)?;
                if ledger.enrollment != *e {
                    return Err(Error::OwnershipConflict);
                }
                return Ok(ledger);
            }
            let occupied: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM conversation_bindings WHERE source=?1 OR context=?2 UNION ALL SELECT 1 FROM conversation_ledgers WHERE source=?1 OR context=?2)",
                params![e.source.operation.as_str(), e.context.as_str()], |r| r.get(0))?;
            if occupied {
                return Err(Error::OwnershipConflict);
            }
            rows::source(self.store, tx, e, e.fence.revision, true)?;
            let ledger = Ledger::new(e.clone()).map_err(Error::Conversation)?;
            tx.execute("INSERT INTO conversation_bindings(conversation,source,context,binding,source_revision) VALUES(?1,?2,?3,?4,?5)",
                params![e.conversation.as_str(),e.source.operation.as_str(),e.context.as_str(),expected,
                    i64::try_from(e.fence.revision).map_err(|_| Error::LimitExceeded)?])?;
            rows::persist(tx, self.store, &ledger, e.fence.revision, true)?;
            Ok(ledger)
        })
    }
    fn observe(&self, id: &Id, deadline: Instant) -> Result<Ledger> {
        let mut connection = self.store.admit(deadline)?;
        let tx = connection.transaction()?;
        ownership_schema::check(&tx, &self.store.identity.generation)?;
        let (ledger, _) = rows::load(self.store, &tx, id)?;
        self.store.binding.check()?;
        connection::check_deadline(deadline)?;
        Ok(ledger)
    }
    fn apply(
        &self,
        id: &Id,
        command: Command,
        deadline: Instant,
    ) -> Result<ClaimOutcome<FreshGrant>> {
        let (ledger, fresh) = conversation::transaction(self.store, deadline, |tx| {
            let (mut ledger, revision) = rows::load(self.store, tx, id)?;
            let admission = matches!(&command, Command::Send(_));
            let active = match &command {
                Command::Send(i) => !ledger.send_replay(i).map_err(Error::Conversation)?,
                Command::Claim(i) => ledger
                    .claim_replay(i)
                    .map_err(Error::Conversation)?
                    .is_none(),
                _ => false,
            };
            if active {
                rows::source(self.store, tx, &ledger.enrollment, revision, true)?;
            }
            let fresh =
                conversation::transition(&mut ledger, command).map_err(Error::Conversation)?;
            rows::persist(tx, self.store, &ledger, revision, admission && active)?;
            Ok((ledger, fresh))
        })?;
        Ok(ClaimOutcome {
            ledger,
            grant: fresh.map(|claim| FreshGrant { claim }),
        })
    }
}
