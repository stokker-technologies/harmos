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
use std::{num::NonZeroUsize, sync::Arc};

// Third Party Imports

// Local Imports
use crate::execution::operations::{
    ExecutionContext, Grpc, ProtobufOperation, Resource, ServingError, Visibility, access::DiscoveryAccess,
};
use crate::operations::FailureKind;
use crate::plugin::Grant;
use crate::{Error, Failure, Identifier, MessageError, OperationPolicy};
use harmos_protocol::host::OperationsGetRequest;
use harmos_protocol::host::OperationsGetResponse;
use harmos_protocol::host::OperationsListRequest;
use harmos_protocol::host::OperationsListResponse;
use harmos_protocol::host::SchemaDescription;
use harmos_protocol::host::SchemasListRequest;
use harmos_protocol::host::SchemasListResponse;
use harmos_protocol::host::StreamIdentity;
use harmos_protocol::host::StreamsListRequest;
use harmos_protocol::host::StreamsListResponse;
use harmos_protocol::schema;
use harmos_storage::follow::Entry;
use harmos_storage::{IdentityKind, IdentitySelection, ReadLimits, StorageManager, StorageSchema, StoredIdentity, query::SchemaSelection};

/* === Constants === */

/* === Macros === */

macro_rules! operation {
    ($name:ident, $request:ty, $response:ty, $service:literal, $method:literal, $resources:expr) => {
        impl ProtobufOperation for $name {
            type Request = $request;
            type Response = $response;
            type Endpoints = ();
            const ID: &'static str = concat!("harmos.host.v1.", $service, "/", $method);
            const GRPC: Option<Grpc> = None;
            const POLICY: OperationPolicy = super::POLICY;
            const VISIBILITY: Visibility = Visibility::Private;
            const RESOURCES: &'static [Resource] = $resources;
            fn grant(request: &Self::Request) -> Result<Option<Grant>, MessageError> {
                Self::authorize(request)
            }
            async fn run(context: ExecutionContext, request: Self::Request, _: &()) -> Result<Self::Response, ServingError> {
                Self::serve(context, request).await.map_err(serving)
            }
        }
    };
}

/* === Type Aliases === */

/* === Structs === */

pub struct List;
pub struct Get;
pub struct Schemas;
pub struct Streams;

/* === Enums === */

/* === Traits === */

/* === Implementations === */

operation!(List, OperationsListRequest, OperationsListResponse, "Operations", "List", &[Resource::of::<DiscoveryAccess>()]);
operation!(Get, OperationsGetRequest, OperationsGetResponse, "Operations", "Get", &[Resource::of::<DiscoveryAccess>()]);
operation!(Schemas, SchemasListRequest, SchemasListResponse, "Schemas", "List", &[Resource::of::<Option<Arc<StorageManager>>>()]);
operation!(Streams, StreamsListRequest, StreamsListResponse, "Streams", "List", &[Resource::of::<Option<Arc<StorageManager>>>()]);

impl List {
    fn authorize(_: &OperationsListRequest) -> Result<Option<Grant>, MessageError> {
        Ok(None)
    }
    async fn serve(context: ExecutionContext, _: OperationsListRequest) -> Result<OperationsListResponse, Error> {
        let access = context.resource::<DiscoveryAccess>().map_err(|_| Error::NotReady { domain: "operation discovery" })?;
        let operations = access.0.discover().map_err(Error::Access)?;
        Ok(OperationsListResponse { operations })
    }
}
impl Get {
    fn authorize(request: &OperationsGetRequest) -> Result<Option<Grant>, MessageError> {
        schema::operation_identity(&request.id).map_err(|error| MessageError::new(error.to_string()))?;
        Ok(None)
    }
    async fn serve(context: ExecutionContext, request: OperationsGetRequest) -> Result<OperationsGetResponse, Error> {
        Self::authorize(&request)?;
        let entries = List::serve(context, OperationsListRequest {}).await?;
        let operation = entries
            .operations
            .into_iter()
            .find(|entry| entry.contract.as_ref().is_some_and(|contract| contract.id == request.id))
            .ok_or(Error::NotFound { entity: "operation" })?;
        Ok(OperationsGetResponse { operation: Some(operation) })
    }
}
impl Schemas {
    fn authorize(request: &SchemasListRequest) -> Result<Option<Grant>, MessageError> {
        grant(Self::ID, "schemas", request.schema.as_deref())
    }
    async fn serve(context: ExecutionContext, request: SchemasListRequest) -> Result<SchemasListResponse, Error> {
        Self::authorize(&request)?;
        let storage = storage(&context)?;
        let schemas = listed(&storage, &SchemaSelection { schema: None }, request.schema.is_some(), |entry: &StorageSchema| {
            request.schema.as_ref().is_none_or(|schema| schema == entry.key.id.as_str()).then(|| SchemaDescription {
                position: Some(entry.position.clone().into()),
                key: Some(entry.key.clone().into()),
                schema: Some(entry.schema.as_ref().clone().into()),
            })
        })
        .await?;
        Ok(SchemasListResponse { schemas })
    }
}
impl Streams {
    fn authorize(request: &StreamsListRequest) -> Result<Option<Grant>, MessageError> {
        grant(Self::ID, "streams", request.schema.as_deref())
    }
    async fn serve(context: ExecutionContext, request: StreamsListRequest) -> Result<StreamsListResponse, Error> {
        Self::authorize(&request)?;
        let storage = storage(&context)?;
        let schema = request.schema.map(Identifier::new).transpose().map_err(harmos_domain::Error::from)?;
        let selection = IdentitySelection { kind: IdentityKind::Streams, schema };
        let streams = listed(&storage, &selection, selection.schema.is_some(), |entry: &StoredIdentity| match entry {
            StoredIdentity::Stream { schema, scope, item, stream, first } => Some(StreamIdentity {
                schema: Some(schema.clone().into()),
                scope: scope.as_ref().map(|scope| scope.to_string()),
                item: item.to_string(),
                stream: stream.to_string(),
                first: Some(first.clone().into()),
            }),
            StoredIdentity::Object { .. } => None,
        })
        .await?;
        Ok(StreamsListResponse { streams })
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn grant(id: &'static str, family: &str, schema: Option<&str>) -> Result<Option<Grant>, MessageError> {
    if let Some(schema) = schema {
        Identifier::new(schema).map_err(|error| MessageError::new(error.to_string()))?;
    }
    let scope = schema.map_or_else(|| format!("{family}:*"), |schema| format!("{family}:schema:{schema}"));
    Ok(Some(Grant::of(id, scope)))
}
fn storage(context: &ExecutionContext) -> Result<Arc<StorageManager>, Error> {
    let resource = context.resource::<Option<Arc<StorageManager>>>().map_err(|_| Error::NotReady { domain: "registry storage" })?;
    resource.as_ref().clone().ok_or(Error::NotReady { domain: "registry storage" })
}
// Invalid Selections Reach the Caller With Their Action; Other Failures Stay Native.
fn serving(error: Error) -> ServingError {
    match error {
        Error::InvalidInput { .. } => ServingError::Handler(Failure::new(FailureKind::Invalid, error.to_string())),
        error => ServingError::Native(Arc::new(error)),
    }
}
// Collects One Response Within the Message Size Every Host Carrier Accepts, Refusing a Larger Selection.
async fn listed<T: Entry, M: prost::Message>(
    storage: &StorageManager, selection: &T::Selection, narrowed: bool, mut select: impl FnMut(&T) -> Option<M>,
) -> Result<Vec<M>, Error> {
    let settings = storage.settings();
    let maximum = settings.transfer_message_bytes().get();
    // Storage Bounds Each Page's Bytes Itself.
    let limits = ReadLimits {
        rows: settings.response.batch_rows,
        bytes: NonZeroUsize::MAX,
    };
    let through = storage.get_saved_position().sequence;
    let (mut after, mut bytes, mut listed) = (0, 0, Vec::new());
    while after < through {
        let page = storage.page::<T>(selection, after, limits).await?;
        let Some(last) = page.entries().last() else { break };
        after = last.position().sequence;
        for entry in page.entries().iter().filter(|entry| entry.position().sequence <= through) {
            let Some(message) = select(entry) else { continue };
            let length = message.encoded_len();
            bytes += 1 + prost::length_delimiter_len(length) + length;
            if bytes > maximum {
                return Err(Error::InvalidInput {
                    field: "registry listing",
                    reason: if narrowed {
                        "the selection for this schema exceeds the maximum response size"
                    } else {
                        "the selection exceeds the maximum response size; select one schema"
                    },
                });
            }
            listed.push(message);
        }
    }
    Ok(listed)
}

/* === Tests === */
