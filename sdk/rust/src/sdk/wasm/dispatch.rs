/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Guest Lifecycle Dispatch

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    sync::{Arc, OnceLock},
};

// Third Party Imports
use prost::Message;
use tokio::sync::watch;

// Local Imports
use super::{
    Initialize, Registration,
    context::{Import, Transport},
};
use crate::sdk::{Context, Error, Plugin, Result, context::ChildTransport, operation::LocalFuture, plugin::Hook};
use harmos_protocol::model::Classification;
use harmos_protocol::model::Failure;
use harmos_protocol::plugin::GuestInitialize;
use harmos_protocol::plugin::GuestInvocation;
use harmos_protocol::plugin::GuestPrepare;
use harmos_protocol::plugin::GuestRegistration;
use harmos_protocol::plugin::OperationAssignments;
use harmos_protocol::plugin::Request;
use harmos_protocol::plugin::Response;
use harmos_protocol::plugin::{guest_command, response};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The component adapter; the import function carries bytes across the WIT boundary.
#[doc(hidden)]
#[derive(Clone)]
pub struct Adapter(Rc<Session>);
struct Session {
    registration: Registration,
    metadata: GuestRegistration,
    import: Arc<Import>,
    owner: RefCell<Option<String>>,
    generations: RefCell<BTreeMap<String, u64>>,
    generation_context: RefCell<Vec<u8>>,
    assignments: Arc<OnceLock<OperationAssignments>>,
    slots: RefCell<BTreeMap<u64, Rc<Slot>>>,
    initialized: Cell<bool>,
    closed: Cell<bool>,
}
struct Slot {
    prepare: GuestPrepare,
    context: RefCell<Option<Context>>,
    running: watch::Sender<bool>,
    cancellation: watch::Sender<Option<String>>,
    attempt: Cell<u32>,
    failed_initialization: Cell<bool>,
}
struct Loan(Rc<Slot>);

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Adapter {
    pub fn new(
        registration: Registration, import: impl Fn(Vec<u8>) -> LocalFuture<'static, Result<Vec<u8>>> + Send + Sync + 'static,
    ) -> Result<Self> {
        let metadata = registration.metadata()?;
        Ok(Self(Rc::new(Session {
            registration,
            metadata,
            import: Arc::new(import),
            owner: RefCell::new(None),
            generations: RefCell::new(BTreeMap::new()),
            generation_context: RefCell::new(Vec::new()),
            assignments: Arc::new(OnceLock::new()),
            slots: RefCell::new(BTreeMap::new()),
            initialized: Cell::new(false),
            closed: Cell::new(false),
        })))
    }
    pub fn metadata(&self) -> &GuestRegistration {
        &self.0.metadata
    }
    pub async fn operate(&self, owner: &str, command: &[u8]) -> Vec<u8> {
        let result = self.0.operate(owner, command).await;
        let result = match result {
            Ok(payload) => response::Result::Payload(payload),
            Err(error) => match error.response("", &self.0.registration.plugin.id) {
                Ok(result) => result,
                Err(status) => response::Result::Failure(Failure {
                    classification: Classification::Refused as i32,
                    code: "invalid_guest_command".into(),
                    message: status.to_string(),
                    ..Default::default()
                }),
            },
        };
        Response { result: Some(result) }.encode_to_vec()
    }
}
impl Session {
    async fn operate(&self, owner: &str, bytes: &[u8]) -> Result<Vec<u8>> {
        if bytes.len() as u64 > self.metadata.message_bytes {
            return Err(invalid("Operate Guest: Command Exceeds MessageSettings.message_bytes"));
        }
        let command = harmos_protocol::guest::decode_command(bytes).map_err(|error| invalid(error.to_string()))?;
        {
            let mut assigned = self.owner.borrow_mut();
            if assigned.as_ref().is_some_and(|assigned| assigned != owner) {
                return Err(invalid("Component Owner Changed"));
            }
            if owner.is_empty() {
                return Err(invalid("Component Owner Is Required"));
            }
            assigned.get_or_insert_with(|| owner.into());
        }
        let phase = command.phase.ok_or_else(|| invalid("Guest Phase Is Required"))?;
        match phase {
            guest_command::Phase::Prepare(prepare) => self.prepare(prepare),
            guest_command::Phase::Initialize(invocation) => {
                let slot = self.slot(invocation.invocation)?;
                if *slot.running.borrow() {
                    return Err(invalid("Guest Invocation Is Running"));
                }
                let context = self.context(&slot, invocation)?;
                *slot.context.borrow_mut() = Some(context);
                Ok(Vec::new())
            }
            guest_command::Phase::Attempt(invocation) => {
                let slot = self.slot(invocation.invocation)?;
                if slot.context.borrow().is_none() {
                    return Err(invalid("Guest Invocation Was Not Initialized"));
                }
                if *slot.running.borrow() {
                    return Err(invalid("Guest Invocation Is Already Running"));
                }
                let context = self.context(&slot, invocation)?;
                slot.attempt.set(context.attempt);
                slot.running.send_replace(true);
                let _loan = Loan(Rc::clone(&slot));
                let operation = self.local(&slot.prepare.operation)?;
                if operation == "harmos.initialize" {
                    if self.initialized.get() {
                        return Err(invalid("Guest Is Already Initialized"));
                    }
                    let initialize =
                        GuestInitialize::decode(slot.prepare.payload.as_slice()).map_err(|error| invalid(error.to_string()))?;
                    if initialize.generation_context.len() != 32 {
                        return Err(invalid("Generation Capability Must Contain 32 Bytes"));
                    }
                    let assignments = initialize.assignments.ok_or_else(|| invalid("Guest Assignments Are Required"))?;
                    validate_assignments(&assignments)?;
                    self.assignments.set(assignments).map_err(|_| invalid("Guest Assignments Are Frozen"))?;
                    *self.generation_context.borrow_mut() = initialize.generation_context;
                    let mut context = context;
                    context.queue.child = Some(self.transport(context.guest_transport()?.context.clone(), true));
                    slot.failed_initialization.set(true);
                    if let Some(Initialize(configure)) = &self.registration.on_initialize {
                        configure.execute(&context, initialize.configuration).await.map_err(|error| mapped(&context, error))?;
                    }
                    slot.failed_initialization.set(false);
                    self.initialized.set(true);
                    return Ok(Vec::new());
                }
                if operation == "harmos.shutdown" {
                    self.closed.set(true);
                    if let Some(Hook(shutdown)) = &self.registration.on_shutdown {
                        shutdown.execute(&context, Vec::new()).await.map_err(|error| mapped(&context, error))?;
                    }
                    self.initialized.set(false);
                    return Ok(Vec::new());
                }
                if !self.initialized.get() || self.closed.get() {
                    return Err(invalid("Guest Is Not Active"));
                }
                let handler = self
                    .registration
                    .plugin
                    .catalog
                    .operations
                    .iter()
                    .find(|entry| entry.id == operation)
                    .ok_or_else(|| invalid("Unknown Guest Operation"))?;
                handler.handler.run.execute(&context, slot.prepare.payload.clone()).await.map_err(|error| mapped(&context, error))
            }
            guest_command::Phase::Cancel(invocation) => {
                if let Ok(slot) = self.slot(invocation) {
                    slot.cancellation.send_replace(Some("Host Cancelled".into()));
                }
                Ok(Vec::new())
            }
            guest_command::Phase::Finalize(invocation) => {
                let slot = self.slots.borrow().get(&invocation).cloned();
                let Some(slot) = slot else {
                    return Ok(Vec::new());
                };
                let mut running = slot.running.subscribe();
                while *running.borrow_and_update() {
                    running.changed().await.map_err(|error| invalid(error.to_string()))?;
                }
                let operation = self.local(&slot.prepare.operation)?;
                if operation == "harmos.shutdown" || slot.failed_initialization.get() {
                    for cleanup in self.registration.plugin.on_stop.iter().chain(&self.registration.on_cleanup) {
                        cleanup()?;
                    }
                }
                self.slots.borrow_mut().remove(&invocation);
                Ok(Vec::new())
            }
        }
    }
    fn local<'a>(&self, operation: &'a str) -> Result<&'a str> {
        let owner = self.owner.borrow();
        let owner = owner.as_ref().ok_or_else(|| invalid("Component Owner Is Required"))?;
        operation.strip_prefix(owner).and_then(|local| local.strip_prefix('.')).ok_or_else(|| invalid("Operation Owner Differs"))
    }
    fn prepare(&self, prepare: GuestPrepare) -> Result<Vec<u8>> {
        if prepare.invocation == 0 || prepare.generation == 0 || prepare.fingerprint.len() != 32 {
            return Err(invalid("Invalid Guest Invocation Identity"));
        }
        if self.generations.borrow().get(&prepare.operation).is_some_and(|generation| *generation != prepare.generation) {
            return Err(invalid("Guest Generation Changed"));
        }
        let operation = self.local(&prepare.operation)?;
        let lifecycle = operation == "harmos.initialize" || operation == "harmos.shutdown";
        if !lifecycle {
            if !self.initialized.get() || self.closed.get() {
                return Err(invalid("Guest Is Not Active"));
            }
            let declarations = self.metadata.declarations.as_ref().expect("validated guest declarations");
            let contract =
                declarations.operations.iter().find(|entry| entry.id == operation).ok_or_else(|| invalid("Unknown Guest Operation"))?;
            if contract.fingerprint != prepare.fingerprint {
                return Err(invalid("Guest Operation Fingerprint Differs"));
            }
            let handler = self
                .registration
                .plugin
                .catalog
                .operations
                .iter()
                .find(|entry| entry.id == operation)
                .expect("declarations and handlers share one builder");
            handler.handler.run.validate(&prepare.payload)?;
            let occupied = self
                .slots
                .borrow()
                .values()
                .filter(|slot| {
                    !slot.prepare.operation.ends_with(".harmos.initialize") && !slot.prepare.operation.ends_with(".harmos.shutdown")
                })
                .count();
            if occupied >= self.registration.capacity {
                return Err(invalid("Guest Operation Capacity Exhausted"));
            }
        } else if super::lifecycle_fingerprint(operation).map_err(|error| invalid(error.to_string()))? != prepare.fingerprint {
            return Err(invalid("Guest Lifecycle Fingerprint Differs"));
        }
        let mut slots = self.slots.borrow_mut();
        if slots.contains_key(&prepare.invocation) {
            return Err(invalid("Guest Invocation Already Exists"));
        }
        self.generations.borrow_mut().insert(prepare.operation.clone(), prepare.generation);
        slots.insert(
            prepare.invocation,
            Rc::new(Slot {
                prepare,
                context: RefCell::new(None),
                running: watch::channel(false).0,
                cancellation: watch::channel(None).0,
                attempt: Cell::new(0),
                failed_initialization: Cell::new(false),
            }),
        );
        Ok(Vec::new())
    }
    fn slot(&self, invocation: u64) -> Result<Rc<Slot>> {
        self.slots.borrow().get(&invocation).cloned().ok_or_else(|| invalid("Guest Invocation Was Not Prepared"))
    }
    fn transport(&self, context: Vec<u8>, retained: bool) -> Arc<dyn ChildTransport> {
        Arc::new(Transport {
            import: Arc::clone(&self.import),
            context,
            generation_context: if retained {
                self.generation_context.borrow().clone()
            } else {
                Vec::new()
            },
            assignments: Arc::clone(&self.assignments),
        })
    }
    fn context(&self, slot: &Slot, invocation: GuestInvocation) -> Result<Context> {
        if invocation.context.len() != 32 {
            return Err(invalid("Attempt Capability Must Contain 32 Bytes"));
        }
        harmos_protocol::guest::validate_values(&invocation.values).map_err(|error| invalid(error.to_string()))?;
        let attempt = slot.attempt.get().checked_add(1).ok_or_else(|| invalid("Guest Attempt Counter Exhausted"))?;
        let declarations = self.metadata.declarations.as_ref().expect("validated guest declarations");
        let mut context = Context::new(
            Request {
                operation: slot.prepare.operation.clone(),
                invocation: slot.prepare.invocation.to_string(),
                attempt,
                ..Default::default()
            },
            self.registration.plugin.id.clone(),
            Plugin::requirements(declarations),
        );
        context.queue.child = Some(self.transport(invocation.context, false));
        context.values = invocation.values;
        context.cancellation = slot.cancellation.clone();
        context.failure_mapper = self.registration.plugin.failure_mapper.clone();
        Ok(context)
    }
}
impl Drop for Loan {
    fn drop(&mut self) {
        self.0.running.send_replace(false);
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn mapped(context: &Context, error: Error) -> Error {
    error.mapped(context.failure_mapper.as_ref()).into_failure(&context.operation, &context.plugin).into()
}

fn invalid(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}
fn validate_assignments(assignments: &OperationAssignments) -> Result<()> {
    let mut locals = BTreeSet::new();
    for entry in &assignments.operations {
        let local =
            entry.operation.split_once('.').map(|(_, local)| local).ok_or_else(|| invalid("Assigned Operation Is Not Qualified"))?;
        harmos_protocol::schema::operation_identity(local).map_err(|error| invalid(error.to_string()))?;
        if entry.generation == 0 || entry.fingerprint.len() != 32 || !locals.insert(local) {
            return Err(invalid("Invalid or Duplicate Guest Assignment"));
        }
    }
    Ok(())
}
/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sdk::{Plugin, Visibility, plugin::Operation};
    use harmos_protocol::plugin::GuestCommand;
    use std::io;

    async fn fail(_: &Context, _: ()) -> Result<()> {
        Err(Error::other(io::Error::other("Reconnect Sensor")))
    }

    #[tokio::test]
    async fn guest_attempt_maps_original_errors_and_retains_handler_identity() {
        for map in [false, true] {
            let mut plugin = Plugin::new("fixture", "1.0.0", |ctx| {
                ctx.register(Operation::new("fixture.fail", Visibility::Public, fail))?;
                Ok(())
            })
            .unwrap();
            if map {
                plugin.failure_mapper = Some(Arc::new(|error| {
                    assert!(error.downcast_ref::<io::Error>().is_some());
                    Some(Error::failure(Classification::Transient, "sensor_unavailable", "Sensor Is Unavailable", "Reconnect Sensor"))
                }));
            }
            let adapter = Adapter::new(Registration::new(plugin), |_| Box::pin(async { panic!("No Child Import Expected") })).unwrap();
            adapter.0.initialized.set(true);
            let fingerprint = adapter.metadata().declarations.as_ref().unwrap().operations[0].fingerprint.clone();
            let operation = "fixture.fixture.fail";
            let invocation = GuestInvocation {
                invocation: 1,
                context: vec![1; 32],
                values: Vec::new(),
            };
            for phase in [
                guest_command::Phase::Prepare(GuestPrepare {
                    invocation: 1,
                    operation: operation.into(),
                    fingerprint,
                    generation: 1,
                    payload: Vec::new(),
                }),
                guest_command::Phase::Initialize(invocation.clone()),
                guest_command::Phase::Attempt(invocation),
            ] {
                let attempt = matches!(&phase, guest_command::Phase::Attempt(_));
                let bytes = adapter.operate("fixture", &GuestCommand { phase: Some(phase) }.encode_to_vec()).await;
                let result = Response::decode(bytes.as_slice()).unwrap().result.unwrap();
                if !attempt {
                    assert!(matches!(result, response::Result::Payload(_)));
                    continue;
                }
                let response::Result::Failure(failure) = result else {
                    panic!("Expected Handler Failure")
                };
                assert_eq!(failure.operation, operation);
                assert_eq!(failure.plugin, "fixture");
                assert_eq!(
                    failure.classification(),
                    if map {
                        Classification::Transient
                    } else {
                        Classification::Permanent
                    }
                );
                assert_eq!(
                    failure.code,
                    if map {
                        "sensor_unavailable"
                    } else {
                        "sdk_error"
                    }
                );
                assert_eq!(
                    failure.message,
                    if map {
                        "Sensor Is Unavailable"
                    } else {
                        "Reconnect Sensor"
                    }
                );
            }
        }
    }
}
