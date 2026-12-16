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
use std::sync::atomic::Ordering;
use std::time::Instant;

// Third Party Imports
use tracing::Instrument;
use tracing::Span;

// Local Imports
use super::*;
use crate::CompoundWrite;
use crate::receipts::Completion;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl StorageManager {
    #[tracing::instrument(name = "storage.manager.admission.admit", level = "debug", skip_all)]
    pub(crate) async fn admit(
        &self, domain: Domain, bytes: usize, count: usize, build: impl FnOnce(u64) -> Result<Operation>,
    ) -> Result<u64> {
        self.admit_mutation(domain, bytes, count, None, false, build).await
    }

    #[tracing::instrument(name = "storage.manager.admission.admit_mutation", level = "debug", skip_all, fields(outcome = "cancelled", bytes = bytes, sequence = tracing::field::Empty, index = tracing::field::Empty))]
    pub(crate) async fn admit_mutation(
        &self, domain: Domain, bytes: usize, count: usize, mutation: Option<Mutation<'_>>, measurement: bool,
        build: impl FnOnce(u64) -> Result<Operation>,
    ) -> Result<u64> {
        self.admit_mutation_owned(domain, bytes, count, mutation, measurement, build).await.map(|(sequence, _)| sequence)
    }

    pub(crate) async fn admit_mutation_owned(
        &self, domain: Domain, bytes: usize, count: usize, mutation: Option<Mutation<'_>>, measurement: bool,
        build: impl FnOnce(u64) -> Result<Operation>,
    ) -> Result<(u64, Option<Completion>)> {
        let result = async {
            if mutation.is_some() && !self.inner.primary.capabilities().mutation_receipts {
                return Err(Error::InvalidInput {
                    field: "storage mutation",
                    reason: "backend does not support mutation receipts",
                });
            }
            // FIFO Within Each Class; Alternate Classes When Both Are Waiting.
            let _class = if measurement {
                Instrument::instrument(self.inner.measurement_admission.lock(), tracing::trace_span!("storage.lock.wait")).await
            } else {
                Instrument::instrument(self.inner.control_admission.lock(), tracing::trace_span!("storage.lock.wait")).await
            };
            let counter = if measurement { &self.inner.measurement_waiting } else { &self.inner.control_waiting };
            counter.fetch_add(1, Ordering::SeqCst);
            let _waiting = WriteWaiter { inner: self.inner.clone(), measurement };
            let resolution = match mutation {
                Some(mutation) => Some(self.resolve_mutation(mutation.id, mutation.fingerprint).await?),
                None => None,
            };
            let bytes = bytes.max(1);
            let byte_capacity = self.inner.settings.request.max_pending_write_bytes.get();
            let batch_capacity = self.inner.settings.request.max_pending_write_batches.get();
            let admitted = self
                .inner
                .wait(None, |state| {
                    if let Err(error) = crate::capacity::admitting(state, true) {
                        return Attempt::Refuse(Refusal::Failed(error));
                    }
                    if let Some(mutation) = mutation {
                        match state.receipts.lookup(
                            mutation.id,
                            &mutation.fingerprint,
                            resolution.as_ref().map(|resolution| &resolution.completion),
                        ) {
                            Ok(ReceiptState::Complete(value)) => {
                                return match value.cursor() {
                                    Ok(cursor) => {
                                        Attempt::Ready(Admitted::Replayed(cursor.sequence, Some(state.receipts.completion(mutation.id))))
                                    }
                                    Err(error) => Attempt::Refuse(Refusal::Failed(error)),
                                };
                            }
                            Ok(ReceiptState::Pending) => {
                                if let Some(sequence) = state.queue.iter().find_map(|entry| match &entry.operation {
                                    Operation::Compound(exchange) if &exchange.mutation().mutation == mutation.id => {
                                        Some(exchange.position.sequence)
                                    }
                                    Operation::SetSchema(exchange) if &exchange.mutation().mutation == mutation.id => {
                                        Some(exchange.value.position.sequence)
                                    }
                                    _ => None,
                                }) {
                                    return Attempt::Ready(Admitted::Replayed(sequence, Some(state.receipts.completion(mutation.id))));
                                }
                                return Attempt::Refuse(Refusal::Failed(Error::InvalidInput {
                                    field: "storage mutation",
                                    reason: "mutation already owns different work",
                                }));
                            }
                            Ok(ReceiptState::Missing) => {}
                            Err(error) => return Attempt::Refuse(Refusal::Failed(error)),
                        }
                    }
                    if bytes > byte_capacity {
                        return Attempt::Refuse(Refusal::Exceeded("pending storage writes"));
                    }
                    state.collect();

                    // FIFO Within Each Class; Alternate Classes When Both Are Waiting.
                    let opposite = if measurement { &self.inner.control_waiting } else { &self.inner.measurement_waiting };
                    let turn = state.prefer_measurement == measurement || opposite.load(Ordering::SeqCst) == 0;
                    if !(turn
                        && state.reserved_batches == 0
                        && state.finishing.is_none()
                        && state.status.pending_bytes <= byte_capacity - bytes
                        && state.status.pending_batches < batch_capacity)
                    {
                        self.inner.relieve_pressure(state, bytes, 1);
                        return Attempt::Wait;
                    }
                    let sequence = match domain {
                        Domain::Data => state.status.accepted.sequence,
                        Domain::Recovery => state.status.recovery_accepted.sequence,
                    };
                    let (Some(last), Some(index)) = (sequence.checked_add(count as u64), state.next.checked_add(1)) else {
                        return Attempt::Refuse(Refusal::Failed(Error::InvalidInput {
                            field: "storage admission",
                            reason: "position overflow",
                        }));
                    };
                    state.reserved = bytes;
                    state.reserved_batches = 1;
                    state.collect();
                    Attempt::Ready(Admitted::Reserved(sequence, last, index))
                })
                .await
                .map_err(Refusal::into_error)?;
            let (sequence, last, index) = match admitted {
                Admitted::Replayed(sequence, completion) => return Ok((sequence, completion)),
                Admitted::Reserved(sequence, last, index) => (sequence, last, index),
            };
            // The Original Exclusive Reservation Owns Capacity and Capture Order.
            // Producer Code Runs Without the State Mutex; Unwind Releases the Permit.
            let mut admission = Admission { inner: self.inner.clone(), active: true };
            let operation =
                tracing::debug_span!("storage.admission.prepare").in_scope(|| build(if count == 0 { sequence } else { sequence + 1 }))?;
            let encoded_bound = tracing::debug_span!("storage.admission.validate")
                .in_scope(|| operation.check_entry_bytes(self.inner.settings.max_batch_bytes()))?;
            if let Operation::Snapshot(snapshot) = &operation
                && (snapshot.len() != 1 || snapshot.as_slice()[0].through.sequence > sequence)
            {
                return Err(Error::InvalidInput {
                    field: "recovery snapshot",
                    reason: "snapshot is ahead of admitted transitions",
                });
            }
            let bytes = match &operation {
                Operation::ObjectGroup { bytes: retained, .. } => *retained,
                Operation::Conditional(_) | Operation::Compound(_) => encoded_bound,
                _ => bytes,
            };
            Span::current().record("sequence", last);
            Span::current().record("index", index);
            let pending = Arc::new(Pending::new(&self.inner, None, index, bytes, encoded_bound, operation));
            let completion;
            {
                let _publication = tracing::debug_span!("storage.admission.publish").entered();
                let mut state = self.inner.state.lock().unwrap();
                if state.status.closing {
                    return Err(Error::Closing { domain: "storage" });
                }
                if let Some(source) = &state.status.failure {
                    return Err(Error::Persistence { source: source.clone() });
                }
                if let Operation::Compound(exchange) = &pending.operation
                    && let [CompoundWrite::Scope { scope, .. }] = exchange.items.as_slice()
                    && state.files.values().any(|file| file.belongs_to_scope(scope))
                {
                    return Err(Error::InvalidInput {
                        field: "scope deletion",
                        reason: "finish or abandon active file productions and await their cleanup before deleting their scope",
                    });
                }
                if let Some(mutation) = mutation {
                    let outcome = MutationValue::Cursor(self.position(last));
                    state.receipts.admit(mutation.id, mutation.fingerprint)?;
                    if let Operation::Compound(exchange) = &pending.operation {
                        exchange.header.set(state.receipts.header(mutation.id)).map_err(|_| Error::InvalidInput {
                            field: "compound mutation",
                            reason: "mutation already published; use a new identity",
                        })?;
                    } else if let Operation::SetSchema(exchange) = &pending.operation {
                        exchange.header.set(state.receipts.header(mutation.id)).map_err(|_| Error::InvalidInput {
                            field: "SetSchema",
                            reason: "mutation already published",
                        })?;
                    } else if let Operation::SampleColumns(appends) = &pending.operation
                        && let [append] = appends.as_slice()
                    {
                        append.header.set(state.receipts.header(mutation.id)).map_err(|_| Error::InvalidInput {
                            field: "sample columns",
                            reason: "use a new identity for new sample work",
                        })?;
                        state.receipts.complete(mutation.id, outcome);
                    } else {
                        state.receipts.complete(mutation.id, outcome);
                    }
                    completion = Some(state.receipts.completion(mutation.id));
                } else {
                    completion = None;
                }
                let target = Target { index, sequence: last };
                match domain {
                    Domain::Data => {
                        state.status.accepted.sequence = last;
                        state.data_accepted = target;
                    }
                    Domain::Recovery => {
                        state.status.recovery_accepted.sequence = last;
                        state.recovery_accepted = target;
                    }
                }
                state.next = index;
                state.prefer_measurement = !measurement;
                state.reserved = 0;
                state.reserved_batches = 0;
                state.queue.push_back(pending);
                state.collect();
                admission.active = false;
            }
            self.inner.notify();
            Ok((last, completion))
        }
        .await;
        Span::current().record("outcome", if result.is_ok() { "completed" } else { "failed" });
        result
    }

    #[tracing::instrument(name = "storage.manager.admission.flush_domain", level = "debug", skip_all, fields(outcome = "cancelled", sequence = tracing::field::Empty, index = tracing::field::Empty))]
    pub(super) async fn flush_domain(&self, domain: Domain, through: Option<&StorageCursor>) -> Result<()> {
        let result = async {
            let mut changed = self.inner.changed.subscribe();
            let target = {
                let mut state = self.inner.state.lock().unwrap();
                if !state.ready {
                    return Err(Error::NotReady { domain: "storage" });
                }
                let target = if let Some(through) = through {
                    state.data_target(through)?
                } else {
                    match domain {
                        Domain::Data => state.data_accepted,
                        Domain::Recovery => state.recovery_accepted,
                    }
                };
                // Explicit Retry Permits Another Bounded Attempt After a Failure.
                if state.status.failure.is_some() {
                    state.status.failure = None;
                    state.retry = state.retry.wrapping_add(1);
                }
                target
            };
            Span::current().record("sequence", target.sequence);
            Span::current().record("index", target.index);
            self.inner.notify();
            loop {
                let notify;
                {
                    let mut state = self.inner.state.lock().unwrap();
                    let flushed = match domain {
                        Domain::Data => state.data_flushed,
                        Domain::Recovery => state.recovery_flushed,
                    };
                    if flushed >= target.index {
                        return Ok(());
                    }
                    if let Some(source) = &state.status.failure {
                        return Err(Error::Persistence { source: source.clone() });
                    }
                    if !state.status.running {
                        return Err(Error::NotReady { domain: "storage worker" });
                    }
                    let request = match domain {
                        Domain::Data => &mut state.data_request,
                        Domain::Recovery => &mut state.recovery_request,
                    };
                    notify = request.is_none_or(|current| target.index < current.index);
                    if notify {
                        *request = Some(target);
                        let now = Instant::now();
                        for entry in state.queue.iter().filter(|entry| entry.index <= target.index && entry.operation.domain() == domain) {
                            entry.ready_at.get_or_init(|| now);
                        }
                    }
                }
                if notify {
                    self.inner.notify();
                }
                changed.changed().await.map_err(|_| Error::NotReady { domain: "storage" })?;
            }
        }
        .await;
        Span::current().record("outcome", if result.is_ok() { "completed" } else { "failed" });
        result
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
