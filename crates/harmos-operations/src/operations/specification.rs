/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Typed Operation Values

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports
use super::{Direction, OperationDefinition, WireDeclaration};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

pub struct OperationSpec<Q: RequestShape> {
    pub declaration: &'static WireDeclaration,
    pub callees: &'static [WireDeclaration],
    pub grant: fn(&Q::Request) -> Option<crate::plugin::Grant>,
    #[doc(hidden)]
    pub marker: std::marker::PhantomData<fn() -> Q>,
}

/* === Enums === */

/* === Traits === */

pub trait RequestShape: 'static {
    type Request: harmos_domain::Portable;
    type Response: harmos_domain::Portable;
    type Input: Direction;
    type Output: Direction;

    fn fingerprint(id: &str) -> crate::operations::Result<harmos_domain::Fingerprint>
    where
        Self: Sized,
    {
        super::catalog::request_fingerprint::<Self>(id)
    }
}

/* === Implementations === */

impl<Q: RequestShape> Copy for OperationSpec<Q> {}

impl<Q: RequestShape> Clone for OperationSpec<Q> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<Q: RequestShape> OperationSpec<Q> {
    pub const fn new(declaration: &'static WireDeclaration) -> Self {
        Self {
            declaration,
            callees: &[],
            grant: |_| None,
            marker: std::marker::PhantomData,
        }
    }

    pub fn definition(&self) -> crate::operations::Result<OperationDefinition> {
        let definition = self.declared()?;
        definition.validate()?;
        Ok(definition)
    }

    #[doc(hidden)]
    pub fn declared(&self) -> crate::operations::Result<OperationDefinition> {
        let definition = self.declaration.declared()?;
        if definition.fingerprint != Q::fingerprint(self.declaration.id)? {
            return Err(harmos_domain::MessageError::borrowed("operation description differs from its request shape").into());
        }
        Ok(definition)
    }

    pub fn named(&self, id: &str) -> crate::operations::Result<OperationDefinition> {
        let mut definition = self.definition()?;
        definition.id = harmos_domain::Identifier::new(id)?;
        definition.fingerprint = (self.declaration.fingerprint)(id)?;
        definition.validate()?;
        Ok(definition)
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
