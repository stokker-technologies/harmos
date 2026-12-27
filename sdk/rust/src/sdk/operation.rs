/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Rust Plugin SDK

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{future::Future, marker::PhantomData, pin::Pin, result, sync::Arc};

// Third Party Imports
use prost_types::FileDescriptorSet;
use tonic::Status;

// Local Imports
use crate::sdk::{Context, Message, Result, Visibility, plugin::Lane};
use harmos_protocol::model::OperationContract;
use harmos_protocol::model::OperationPolicy;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

pub(crate) type LocalFuture<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

/* === Structs === */

/// A Plugin Operation; Compose It With `..Operation::new(id, visibility, handler)`.
#[derive(Clone)]
pub struct Operation {
    pub id: String,
    pub visibility: Visibility,
    pub description: String,
    pub lane: Option<Lane>,
    pub policy: Option<OperationPolicy>,
    pub replay_safe: bool,
    pub handler: OperationHandler,
}

/// An Operation's Typed Handler With Its Request and Response Messages.
#[derive(Clone)]
pub struct OperationHandler {
    pub(crate) run: Arc<dyn Handler>,
    pub(crate) types: FileDescriptorSet,
    request: String,
    response: String,
}

struct TypedHandler<Q, R, H> {
    handler: H,
    marker: PhantomData<fn(Q) -> R>,
}

/* === Enums === */

/* === Traits === */

pub(crate) trait Handler: Send + Sync {
    fn validate(&self, payload: &[u8]) -> result::Result<(), Status>;
    fn execute<'a>(&'a self, context: &'a Context, payload: Vec<u8>) -> LocalFuture<'a, Result<Vec<u8>>>;
}

/* === Implementations === */

impl Operation {
    pub fn new<Q, R, H>(id: impl Into<String>, visibility: Visibility, handler: H) -> Self
    where
        Q: Message,
        R: Message,
        H: for<'a> AsyncFn(&'a Context, Q) -> Result<R> + Send + Sync + 'static,
    {
        let mut types = Q::types();
        crate::sdk::message::merge_descriptor_types(&mut types, R::types());
        Self {
            id: id.into(),
            visibility,
            description: String::new(),
            lane: None,
            policy: None,
            replay_safe: false,
            handler: OperationHandler {
                run: Arc::new(TypedHandler { handler, marker: PhantomData }),
                types,
                request: Q::name(),
                response: R::name(),
            },
        }
    }

    pub(crate) fn contract(&self) -> OperationContract {
        OperationContract {
            id: self.id.clone(),
            request: self.handler.request.clone(),
            response: self.handler.response.clone(),
            visibility: self.visibility as i32,
            description: self.description.clone(),
            lane: self.lane.as_ref().map(|lane| lane.name().to_owned()).unwrap_or_default(),
            policy: self.policy,
            replay_safe: self.replay_safe,
            ..Default::default()
        }
    }
}

impl<Q, R, H> Handler for TypedHandler<Q, R, H>
where
    Q: Message,
    R: Message,
    H: for<'a> AsyncFn(&'a Context, Q) -> Result<R> + Send + Sync + 'static,
{
    fn validate(&self, payload: &[u8]) -> result::Result<(), Status> {
        Q::decode(payload).map(|_| ()).map_err(|error| Status::invalid_argument(error.to_string()))
    }

    fn execute<'a>(&'a self, context: &'a Context, payload: Vec<u8>) -> LocalFuture<'a, Result<Vec<u8>>> {
        Box::pin(async move {
            let request = Q::decode(payload.as_slice()).map_err(|error| Status::invalid_argument(error.to_string()))?;
            Ok((self.handler)(context, request).await?.encode_to_vec())
        })
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
