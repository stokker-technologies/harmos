/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports
use super::*;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl StorageManager {
    #[tracing::instrument(name = "storage.manager.writes.write_schema", level = "debug", skip_all)]
    pub async fn write_schema(&self, key: SchemaKey, schema: impl Into<Arc<crate::schema::graph::Schema>>) -> Result<StorageCursor> {
        self.admit_schema(key, schema.into()).await
    }

    #[tracing::instrument(name = "storage.manager.writes.admit_schema", level = "debug", skip_all)]
    pub(crate) async fn admit_schema(&self, key: SchemaKey, schema: Arc<crate::schema::graph::Schema>) -> Result<StorageCursor> {
        schema.prepare(&harmos_domain::config::SchemaSettings::default()).map_err(|_| Error::InvalidInput {
            field: "storage schema",
            reason: "invalid message fields",
        })?;
        let bytes = StorageSchema::new(self.position(u64::MAX), key.clone(), schema.clone()).encoded_bytes()?;
        let sequence = self
            .admit_mutation(Domain::Data, bytes, 1, None, false, |sequence| {
                Ok(Operation::Schema(StorageBatch::new(vec![StorageSchema::new(self.position(sequence), key, schema)])))
            })
            .await?;
        Ok(self.position(sequence))
    }

    #[tracing::instrument(name = "storage.manager.writes.append_records", level = "debug", skip_all)]
    pub async fn append_records(&self, records: Vec<RecordInput>) -> Result<StorageCursor> {
        self.admit_records(records, None).await
    }

    #[tracing::instrument(name = "storage.manager.writes.admit_records", level = "debug", skip_all)]
    pub(crate) async fn admit_records(&self, records: Vec<RecordInput>, mutation: Option<Mutation<'_>>) -> Result<StorageCursor> {
        if records.is_empty() {
            return Ok(self.status().accepted);
        }
        let bytes = records.iter().try_fold(0usize, |bytes, record| {
            bytes.checked_add(record.encoded_bytes(self.inner.primary.get_history())?).ok_or(Error::InvalidInput {
                field: "storage admission",
                reason: "size overflow",
            })
        })?;
        let sequence = self
            .admit_mutation(Domain::Data, bytes, records.len(), mutation, false, |first| {
                Ok(Operation::Records(StorageBatch::new(
                    records.into_iter().enumerate().map(|(index, record)| record.stored(self.position(first + index as u64))).collect(),
                )))
            })
            .await?;
        Ok(self.position(sequence))
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
