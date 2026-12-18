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
use std::{future::Future, pin::Pin, sync::Arc};

// Third Party Imports
use tonic::metadata::MetadataMap;

// Local Imports
use super::middleware::{Enter, Invocation, Middleware};
use crate::Result;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

pub type Authentication<'a, P> = Pin<Box<dyn Future<Output = Result<P>> + Send + 'a>>;

/* === Structs === */

pub struct Authenticate<A> {
    authenticator: Arc<A>,
}

/* === Enums === */

/* === Traits === */

pub trait Authenticator: Send + Sync + 'static {
    type Principal: Send + Sync + 'static;
    fn authenticate<'a>(&'a self, call: &'a Invocation) -> Authentication<'a, Self::Principal>;
}

/* === Implementations === */

impl<A: Authenticator> Authenticate<A> {
    pub fn new(authenticator: Arc<A>) -> Self {
        Self { authenticator }
    }
}

impl<A: Authenticator> Middleware for Authenticate<A> {
    fn enter<'a>(&'a self, call: &'a mut Invocation) -> Enter<'a> {
        Box::pin(async move {
            let principal = self.authenticator.authenticate(call).await?;
            call.context_mut().insert(principal)
        })
    }
}

/* === Public Functions === */

/// The Token Of An `authorization: Bearer <token>` Header; The Scheme Is Case-Insensitive.
///
/// Returns None When The Header Is Missing, Repeated, Not ASCII, Uses Another Scheme Or Carries An Empty Token.
pub fn bearer(metadata: &MetadataMap) -> Option<&str> {
    let mut values = metadata.get_all("authorization").iter();
    let value = values.next()?.to_str().ok()?;
    if values.next().is_some() {
        return None;
    }
    let (scheme, token) = value.split_once(' ')?;
    let token = token.trim_matches(' ');
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty() && !token.contains(' ')).then_some(token)
}

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata(values: &[&str]) -> MetadataMap {
        let mut metadata = MetadataMap::new();
        for value in values {
            metadata.append("authorization", value.parse().unwrap());
        }
        metadata
    }

    #[test]
    fn bearer_reads_one_well_formed_token() {
        assert_eq!(bearer(&metadata(&["Bearer device-token"])), Some("device-token"));
        assert_eq!(bearer(&metadata(&["bearer  device-token "])), Some("device-token"));
        for refused in [&[][..], &["Basic dXNlcg=="], &["Bearer "], &["Bearer"], &["Bearer two tokens"], &["Bearer a", "Bearer b"]] {
            assert_eq!(bearer(&metadata(refused)), None, "{refused:?}");
        }
    }
}
