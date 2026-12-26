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
use serde::{Deserialize, Serialize};

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The gRPC Method an Author Declares for an Operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grpc {
    pub package: &'static str,
    pub service: &'static str,
    pub method: &'static str,
    /// Promise a Cooperative Final Result on the Method's Control Stream.
    pub managed: bool,
}

/// The gRPC Method an Operation Contract Carries.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrpcRoute {
    pub package: String,
    pub service: String,
    pub method: String,
    pub managed: bool,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Grpc {
    pub const fn new(package: &'static str, service: &'static str, method: &'static str) -> Self {
        Self { package, service, method, managed: false }
    }
}

impl From<Grpc> for GrpcRoute {
    fn from(grpc: Grpc) -> Self {
        Self {
            package: grpc.package.to_owned(),
            service: grpc.service.to_owned(),
            method: grpc.method.to_owned(),
            managed: grpc.managed,
        }
    }
}

impl GrpcRoute {
    pub fn validate(&self) -> Result<(), super::ContractError> {
        let id = format!("{}.{}/{}", self.package, self.service, self.method);
        use harmos_protocol::schema::{Executor, operation_identity};
        if operation_identity(&id).map_err(|_| super::ContractError::Grpc)? != Executor::Host {
            return Err(super::ContractError::Grpc);
        }
        if self.package.is_empty()
            || self.package.len() > 255
            || self.service.len() > 255
            || self.service.contains('.')
            || self.method.len() > 255
            || self.package.starts_with("grpc.")
        {
            return Err(super::ContractError::Grpc);
        }
        Ok(())
    }

    pub fn path(&self) -> String {
        format!("/{}.{}/{}", self.package, self.service, self.method)
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
