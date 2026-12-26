/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/* === Modules === */

mod delivery;

/* === Re-Exports === */

pub use delivery::{Context, ContextError, Delivery, EncodingError, encode_borrowed, encoding_memory_bytes};

/* === Imports === */

// Standard Library Imports
use std::borrow::Cow;
use std::collections::BTreeSet;
// Third Party Imports
use serde::{Deserialize, Serialize};
// Local Imports
use crate::operations::{Contract, ContractError, ReplaySafety, RetryPolicy, Visibility, WireDeclaration};
use crate::{Identifier, IdentifierError};
use harmos_domain::config::SchemaSettings;
use harmos_domain::schema::declaration::Definition as SchemaDefinition;
use harmos_domain::schema::graph::Schema;
use harmos_domain::schema::{self};

/* === Constants === */

const MAX_LISTENERS: usize = 4096;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

pub struct Entry {
    pub id: &'static str,
    pub source: SourceDeclaration,
    pub callback: WireDeclaration,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "DecodedDefinition")]
pub struct Definition {
    id: Identifier,
    source: Source,
    callback: Contract,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DecodedDefinition {
    id: Identifier,
    source: Source,
    callback: Contract,
}

pub struct Declarations;

/* === Enums === */

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Source {
    Record { id: Cow<'static, str>, row: Schema },
    Stream { id: Cow<'static, str>, row: Schema },
}

pub enum SourceDeclaration {
    Record { id: &'static str, row: SchemaDefinition },
    Stream { id: &'static str, row: SchemaDefinition },
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Identity(#[from] IdentifierError),

    #[error("invalid listener source: {reason}")]
    Source { reason: &'static str },

    #[error(transparent)]
    Schema(#[from] schema::Error),

    #[error(transparent)]
    Contract(#[from] ContractError),

    #[error("invalid listener callback: {reason}")]
    Callback { reason: &'static str },

    #[error("duplicate listener or callback operation `{id}`")]
    Duplicate { id: String },

    #[error("selected listener catalog exceeds 4096 leaves")]
    Limit,

    #[error("listener projection count differs from its declared leaf count")]
    Count,
}

/* === Traits === */

/* === Implementations === */

impl Source {
    pub fn id(&self) -> &str {
        match self {
            Self::Record { id, .. } | Self::Stream { id, .. } => id,
        }
    }

    pub fn schema(&self) -> &Schema {
        match self {
            Self::Record { row, .. } | Self::Stream { row, .. } => row,
        }
    }

    fn validate(&self) -> Result<(), Error> {
        if self.id().trim().is_empty() || self.id().chars().any(char::is_control) {
            return Err(Error::Source {
                reason: "source identities must be nonempty and contain no control characters",
            });
        }
        self.schema().prepare(&SchemaSettings::default()).map_err(schema::Error::from)?;
        Ok(())
    }
}

impl SourceDeclaration {
    pub fn row(&self) -> SchemaDefinition {
        match self {
            Self::Record { row, .. } | Self::Stream { row, .. } => *row,
        }
    }

    pub fn source(&self) -> Result<Source, Error> {
        let row = Schema::from_declaration(self.row(), &SchemaSettings::default()).map_err(schema::Error::from)?;
        Ok(match self {
            Self::Record { id, .. } => Source::Record { id: Cow::Borrowed(id), row },
            Self::Stream { id, .. } => Source::Stream { id: Cow::Borrowed(id), row },
        })
    }
}

impl Entry {
    pub const fn record<R: harmos_domain::Portable>(id: &'static str, record: &'static str, callback: WireDeclaration) -> Self {
        Self {
            id,
            source: SourceDeclaration::Record { id: record, row: R::DEFINITION },
            callback,
        }
    }

    pub const fn stream<R: harmos_domain::Portable>(id: &'static str, stream: &'static str, callback: WireDeclaration) -> Self {
        Self {
            id,
            source: SourceDeclaration::Stream { id: stream, row: R::DEFINITION },
            callback,
        }
    }

    pub fn definition(&self) -> Result<Definition, Error> {
        let id = Identifier::new(self.id)?;
        let source = self.source.source()?;
        let callback = self.callback.contract()?;
        Definition::new(id, source, callback)
    }
}

impl Definition {
    pub fn new(id: Identifier, source: Source, callback: Contract) -> Result<Self, Error> {
        source.validate()?;
        let operation = callback.operation();
        if operation.visibility != Visibility::Public
            || operation.policy.retries != RetryPolicy::Never
            || operation.replay != ReplaySafety::Unknown
        {
            return Err(Error::Callback {
                reason: "callbacks must be Shared, Never retry or restart, and Unknown replay safety",
            });
        }
        let matches = delivery::matches(callback.request(), source.schema(), &SchemaSettings::default()).map_err(schema::Error::from)?;
        if !matches || !callback.response().fields().is_empty() {
            return Err(Error::Callback {
                reason: "callback request must be exactly Delivery<Row> for this source, with a unit response",
            });
        }
        Ok(Self { id, source, callback })
    }

    pub fn id(&self) -> &Identifier {
        &self.id
    }
    pub fn source(&self) -> &Source {
        &self.source
    }
    pub fn callback(&self) -> &Contract {
        &self.callback
    }
}

impl TryFrom<DecodedDefinition> for Definition {
    type Error = Error;
    fn try_from(decoded: DecodedDefinition) -> Result<Self, Self::Error> {
        Self::new(decoded.id, decoded.source, decoded.callback)
    }
}

impl Declarations {
    pub fn from_tree(entries: &[crate::catalog::Node<Entry>]) -> Result<Vec<Definition>, Error> {
        let expected = crate::catalog::count(entries);
        collect(expected, |visit| crate::catalog::try_for_each(entries, visit))
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn collect(
    expected: usize, project: impl FnOnce(&mut dyn FnMut(&Entry) -> Result<(), Error>) -> Result<(), Error>,
) -> Result<Vec<Definition>, Error> {
    if expected > MAX_LISTENERS {
        return Err(Error::Limit);
    }
    let mut definitions = Vec::with_capacity(expected);
    let mut listeners = BTreeSet::new();
    let mut callbacks = BTreeSet::new();
    let mut visited = 0usize;
    project(&mut |entry| {
        visited = visited.checked_add(1).ok_or(Error::Limit)?;
        if visited > MAX_LISTENERS {
            return Err(Error::Limit);
        }
        if visited > expected {
            return Err(Error::Count);
        }
        let definition = entry.definition()?;
        if !listeners.insert(definition.id.clone()) {
            return Err(Error::Duplicate { id: definition.id.to_string() });
        }
        if !callbacks.insert(definition.callback.operation().id.clone()) {
            return Err(Error::Duplicate {
                id: definition.callback.operation().id.to_string(),
            });
        }
        definitions.push(definition);
        Ok(())
    })?;
    if visited != expected {
        return Err(Error::Count);
    }
    Ok(definitions)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operations::NoStream;

    struct Heard;

    impl crate::operations::RequestShape for Heard {
        type Request = Delivery<()>;
        type Response = ();
        type Input = NoStream;
        type Output = NoStream;
    }
    static HEARD_DESCRIPTION: crate::operations::WireDeclaration = crate::operations::WireDeclaration {
        visibility: Visibility::Public,
        ..crate::operations::WireDeclaration::request::<Heard>("fixture.heard", crate::model::operations::lifecycle::POLICY)
    };

    const HEARD_OPERATION: crate::operations::OperationSpec<Heard> = crate::operations::OperationSpec::<Heard>::new(&HEARD_DESCRIPTION);

    #[test]
    fn values_validate_sources_and_callback_shapes() {
        let listener = Entry::stream::<()>("fixture.rows", "fixture.samples", *HEARD_OPERATION.declaration);
        let definition = listener.definition().unwrap();
        assert_eq!(definition.source().id(), "fixture.samples");
        assert_eq!(definition.callback().operation().id.as_str(), "fixture.heard");
        assert!(matches!(
            crate::inventory::listeners::validate(&[definition], &[]),
            Err(crate::inventory::listeners::Error::Callback { id }) if id == "fixture.heard"
        ));

        let listener = Entry::record::<()>("fixture.rows", "", *HEARD_OPERATION.declaration);
        assert!(matches!(listener.definition(), Err(Error::Source { .. })));

        let mut callback = *HEARD_OPERATION.declaration;
        callback.visibility = Visibility::Protected;
        let listener = Entry::stream::<()>("fixture.rows", "fixture.samples", callback);
        assert!(matches!(listener.definition(), Err(Error::Callback { .. })));

        let mut callback = *HEARD_OPERATION.declaration;
        callback.request = <() as harmos_domain::schema::Described>::DEFINITION;
        let listener = Entry::stream::<()>("fixture.rows", "fixture.samples", callback);
        assert!(listener.definition().is_err());
    }

    #[test]
    fn duplicate_callbacks_are_refused_when_values_are_composed() {
        const ENTRIES: &[crate::catalog::Node<Entry>] = &[
            crate::catalog::Node::Leaf(Entry::stream::<()>("fixture.first", "fixture.samples", *HEARD_OPERATION.declaration)),
            crate::catalog::Node::Leaf(Entry::record::<()>("fixture.second", "fixture.record", *HEARD_OPERATION.declaration)),
        ];
        assert!(matches!(Declarations::from_tree(ENTRIES), Err(Error::Duplicate { id }) if id == "fixture.heard"));
    }
}
