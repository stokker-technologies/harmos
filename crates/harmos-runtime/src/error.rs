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
use std::convert::Infallible;
use std::{error, iter, sync::Arc};
// Third Party Imports
use tonic::Status;

// Local Imports
use crate::plugin::grpc::CallError;
use harmos_protocol::model;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

#[derive(Debug, thiserror::Error)]
pub enum Error<E = Infallible> {
    #[error("invalid lane `{name}`: {reason}")]
    InvalidLane { name: &'static str, reason: &'static str },

    #[error("snapshot entry is {bytes} bytes; segment limit is {limit} bytes")]
    SnapshotEntry { bytes: usize, limit: usize },

    #[error(transparent)]
    Dependency(#[from] harmos_operations::execution::ResourceError),

    #[error("runtime stop budget expired during {phase}; cleanup remains owned")]
    StopTimeout { phase: &'static str },

    #[error("application stop failed ({stop}); cleanup also failed: {cleanup}")]
    ApplicationLifecycle {
        stop: Arc<Error>,

        #[source]
        cleanup: Arc<Error>,
    },

    #[error("authenticated caller identity is required")]
    Unauthenticated,

    #[error("caller is not permitted to perform this action")]
    PermissionDenied,

    #[error("record protobuf schema is invalid: {source}")]
    RecordSchema {
        #[source]
        source: crate::schema::Error,
    },

    #[error("record protobuf payload is invalid: {source}")]
    RecordPayload {
        #[source]
        source: crate::schema::PayloadError,
    },

    #[error("record declaration is unavailable: {source}")]
    RecordDeclaration {
        #[source]
        source: crate::state::DecodeError,
    },

    #[error(transparent)]
    OperationRefused(#[from] crate::Refusal),

    #[error("operation child lane `{child}` would cycle with held lane `{parent}`")]
    OperationLaneCycle { parent: String, child: String },

    #[cfg(feature = "plugin-guest")]
    #[error("operation caller is unavailable: {source}")]
    OperationCaller {
        #[source]
        source: crate::guest::host::plugin::DispatchError,
    },

    #[error("caller `{caller}` may not invoke operation `{operation}` on `{owner}`")]
    OperationUnauthorized { caller: String, owner: String, operation: String },

    #[error("operation `{operation}` payload is unreadable: {source}")]
    OperationPayload {
        operation: String,

        #[source]
        source: harmos_domain::MessageError,
    },

    #[error("operation `{operation}` panicked")]
    OperationPanicked { operation: String },

    #[error(
        "Admit Plugin Requirement `{operation}`: The Plugin Was Built Against a Different Host Version (Plugin SDK {sdk}, Host Runtime {host}); Update the Host, or Rebuild the Plugin Against This Host's SDK",
        host = env!("CARGO_PKG_VERSION")
    )]
    HostRequirementDiffers { operation: String, sdk: String },

    #[error(
        "Admit Plugin Requirement `{operation}`: Plugin `{caller}` Was Built Against a Different Declaration Than Plugin `{provider}` Serves; Rebuild Both Against the Same Declaration"
    )]
    PluginRequirementDiffers { operation: String, caller: String, provider: String },

    #[error("native foundation is invalid: {source}")]
    Foundation {
        #[source]
        source: harmos_domain::Error,
    },

    #[error("operation declaration is invalid: {source}")]
    OperationDeclaration {
        #[source]
        source: harmos_operations::operations::Error,
    },

    #[error(transparent)]
    OperationInvocation(#[from] harmos_operations::execution::operations::InvocationError),

    // Prints its own line; the cause is the source, read through `failure()`.
    #[error("operation `{operation}` failed")]
    OperationFailed {
        operation: String,

        #[source]
        source: Arc<dyn error::Error + Send + Sync>,
    },

    #[error("operation `{operation}` could not finalize its invocation state")]
    OperationFinalization {
        operation: String,
        outcome: Option<Arc<Error>>,

        #[source]
        source: Arc<Error>,
    },

    #[error("operation physical settlement failed: {source}")]
    OperationSettlement {
        #[source]
        source: Arc<Error>,
    },

    #[cfg(feature = "plugin-guest")]
    #[error("plugin lifecycle failed: {source}")]
    PluginLifecycle {
        #[source]
        source: Box<crate::guest::host::plugin::PluginFailure>,
    },

    #[error("{domain} task failed: {source}")]
    TaskFailed {
        domain: &'static str,

        #[source]
        source: Arc<dyn error::Error + Send + Sync>,
    },

    #[error("{domain} is not ready")]
    NotReady { domain: &'static str },

    #[error("persistence failed: {source}")]
    Persistence {
        #[source]
        source: Arc<Error>,
    },

    #[error("{domain} admission is closed")]
    Closing { domain: &'static str },

    #[error("{domain} `{name}` is already registered")]
    AlreadyRegistered { domain: &'static str, name: String },

    #[error("{domain} `{name}` is not registered")]
    NotRegistered { domain: &'static str, name: String },

    #[error("backend {operation} failed ({kind:?}): {source}")]
    Backend {
        operation: &'static str,
        kind: BackendFailure,

        #[source]
        source: Box<dyn error::Error + Send + Sync>,
    },

    #[error("invalid {field}: {reason}")]
    InvalidInput { field: &'static str, reason: &'static str },

    #[error("{resource} capacity is exhausted")]
    ResourceExhausted { resource: &'static str },

    #[error("positions belong to different store histories")]
    DifferentHistory,

    #[error("the read view has expired")]
    ViewExpired,

    #[error("retained data begins at {available}, but {requested} was requested")]
    Gap { requested: u64, available: u64 },

    #[error("required journal capture failed")]
    CaptureFailed,

    #[error("the requested state boundary splits a logical commit")]
    IncompleteCommit,

    #[error("the logical commit could not be prepared: {0}")]
    Preparation(PreparationError),

    #[error("the transaction was refused: {0}")]
    Rejected(E),

    #[error("the undo conflicts with the current state: {0}")]
    UndoConflict(E),

    #[error("the redo conflicts with the current state: {0}")]
    RedoConflict(E),

    #[error("this principal has nothing to undo in scope")]
    NothingToUndo,

    #[error("this principal has nothing to redo in scope")]
    NothingToRedo,

    #[error("the supplied origin is above the requested position")]
    OriginAhead,

    #[error("the requested query frontier is above the applied position")]
    FrontierAhead,

    #[error("the requested position is beneath the retained-history horizon")]
    BeneathHorizon,

    #[error("the requested position is below the in-memory tail's floor")]
    BeyondTail,

    #[error("the journal is not admitting requests")]
    Unavailable,
}

pub use harmos_storage::BackendFailure;

pub use harmos_domain::state::PreparationError;

/* === Traits === */

/* === Implementations === */

impl<E> From<harmos_storage::Error> for Error<E> {
    fn from(error: harmos_storage::Error) -> Self {
        match error {
            harmos_storage::Error::OperationFailed { operation, source } => Self::OperationFailed { operation, source },
            harmos_storage::Error::NotReady { domain } => Self::NotReady { domain },
            harmos_storage::Error::IndexNotFound { name } => Self::NotRegistered {
                domain: "storage index",
                name: name.to_string(),
            },
            harmos_storage::Error::Persistence { source } => Self::Persistence {
                source: Arc::new(Arc::try_unwrap(source).map(Error::from).unwrap_or_else(|source| {
                    Error::backend("storage persistence", source.backend_failure().unwrap_or(BackendFailure::Permanent), source)
                })),
            },
            harmos_storage::Error::Closing { domain } => Self::Closing { domain },
            harmos_storage::Error::AlreadyRegistered { domain, name } => Self::AlreadyRegistered { domain, name },
            harmos_storage::Error::Backend { operation, kind, source } => Self::Backend { operation, kind, source },
            harmos_storage::Error::InvalidInput { field, reason } => Self::InvalidInput { field, reason },
            harmos_storage::Error::ResourceExhausted { resource } => Self::ResourceExhausted { resource },
            harmos_storage::Error::Gap { requested, available } => Self::Gap { requested, available },
            harmos_storage::Error::Domain(source) => source.into(),
        }
    }
}

impl<E> From<harmos_domain::Error> for Error<E> {
    fn from(error: harmos_domain::Error) -> Self {
        match error {
            harmos_domain::Error::InvalidInput { field, reason } => Self::InvalidInput { field, reason },
            harmos_domain::Error::ResourceExhausted { resource } => Self::ResourceExhausted { resource },
            harmos_domain::Error::DifferentHistory => Self::DifferentHistory,
            harmos_domain::Error::Corrupt { operation, source } => Self::backend(operation, BackendFailure::Corrupt, source),
            source => Self::Foundation { source },
        }
    }
}

impl<E> From<harmos_operations::operations::ContextError> for Error<E> {
    fn from(error: harmos_operations::operations::ContextError) -> Self {
        use harmos_operations::operations::ContextError;
        match error {
            harmos_operations::operations::ContextError::EmptyScope => Self::InvalidInput {
                field: "invocation scope",
                reason: "Bind Invocation Scope: scope must be nonempty",
            },
            ContextError::Duplicate { name } => Self::AlreadyRegistered { domain: "call context", name },
            ContextError::Missing { name } => Self::NotRegistered { domain: "call context", name },
            ContextError::Decode { .. } => Self::InvalidInput {
                field: "call context",
                reason: "portable value is unreadable",
            },
            ContextError::Budget => Self::InvalidInput {
                field: "call context",
                reason: "portable values exceed their budget",
            },
        }
    }
}

impl Error {
    pub(crate) fn with_retry(self, operation: &str, retry: model::OperationRetry) -> Self {
        let Self::OperationFailed { operation: failed, source } = self else {
            return self;
        };
        let Some(CallError::Remote(failure)) = source.downcast_ref() else {
            return Self::OperationFailed { operation: failed, source };
        };
        let mut wire = model::Failure::from(failure.as_ref());
        if wire.retry.is_none() || wire.operation == operation {
            wire.retry = Some(retry);
        }
        let source = Arc::new(CallError::Remote(Box::new(wire.into())));
        Self::OperationFailed { operation: failed, source }
    }

    pub(crate) fn explicit_status(&self) -> Option<Status> {
        let mut error = self;
        for _ in 0..32 {
            match error {
                Self::TaskFailed { source, .. } | Self::OperationFailed { source, .. } => {
                    if let Some(status) = source.downcast_ref::<Status>() {
                        return Some(status.clone());
                    }
                    error = source.downcast_ref::<Self>()?;
                }
                _ => return None,
            }
        }
        None
    }
}

impl<E> Error<E> {
    pub(crate) fn operation_failure(&self) -> Option<harmos_operations::Failure> {
        if let Some(failure) = self.failure() {
            return Some(failure.clone());
        }
        match self {
            Self::OperationUnauthorized { operation, .. } => Some(harmos_operations::Failure::wrong_caller(operation)),
            Self::OperationFailed { source, .. } | Self::TaskFailed { source, .. } => operation_failure(source.as_ref()),
            Self::OperationFinalization { outcome, source, .. } => {
                outcome.as_deref().and_then(Error::operation_failure).or_else(|| source.operation_failure())
            }
            Self::OperationSettlement { source } => source.operation_failure(),
            _ => None,
        }
    }

    // The structured failure this error carries from a plugin, with its cause
    // written once at the origin and the operation frame the host added.
    pub fn failure(&self) -> Option<&harmos_operations::Failure> {
        match self {
            Self::ApplicationLifecycle { stop, cleanup } => stop.failure().or_else(|| cleanup.failure()),
            Self::OperationFailed { source, .. } | Self::TaskFailed { source, .. } => carried(source.as_ref()),
            // The Attempt's Outcome Names The Failure; Cleanup Is Secondary
            Self::OperationFinalization { outcome, source, .. } => outcome.as_deref().and_then(Error::failure).or_else(|| source.failure()),
            Self::OperationSettlement { source } => source.failure(),
            Self::OperationInvocation(source) => carried(source),
            #[cfg(feature = "plugin-guest")]
            Self::PluginLifecycle { source } => carried(source.as_ref()),
            _ => None,
        }
    }

    pub fn backend(operation: &'static str, kind: BackendFailure, source: impl error::Error + Send + Sync + 'static) -> Self {
        Self::Backend {
            operation,
            kind,
            source: Box::new(source),
        }
    }
}

impl<E> From<harmos_query::Error> for Error<E> {
    fn from(error: harmos_query::Error) -> Self {
        Self::from(harmos_storage::Error::from(error))
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn operation_failure(mut source: &(dyn error::Error + 'static)) -> Option<harmos_operations::Failure> {
    use prost::Message;
    loop {
        if let Some(error) = source.downcast_ref::<Error>() {
            return error.operation_failure();
        }
        if let Some(status) = source.downcast_ref::<Status>()
            && !status.details().is_empty()
        {
            return harmos_protocol::model::Failure::decode(status.details())
                .ok()
                .map(Into::into)
                .or_else(|| harmos_operations::Failure::decode(status.details()).ok());
        }
        if let Some(harmos_operations::execution::ServingError::Native(error)) = source.downcast_ref() {
            source = error.as_ref();
            continue;
        }
        source = source.source()?;
    }
}

// The first failure along a source chain, read through the carrier that
// transported it where that carrier hides it behind a transparent line.
fn carried<'a>(source: &'a (dyn error::Error + 'static)) -> Option<&'a harmos_operations::Failure> {
    iter::successors(Some(source), |link| link.source()).find_map(|link| {
        if let Some(error) = link.downcast_ref::<Error>() {
            return error.failure();
        }

        #[cfg(all(feature = "plugin-guest", not(target_arch = "wasm32")))]
        if let Some(error) = link.downcast_ref::<crate::operations::ComponentError>() {
            return error.failure();
        }
        harmos_operations::Failure::find(link)
    })
}

/* === Tests === */
