/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Inert Protocol Generation Fixtures

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports

use harmos_operations::operations::{OperationPolicy, RetryPolicy};

/* === Constants === */

const POLICY: OperationPolicy = OperationPolicy {
    timeout: std::time::Duration::from_secs(1),
    attempt_timeout: std::time::Duration::from_secs(1),
    cancellation_timeout: std::time::Duration::ZERO,
    retries: RetryPolicy::Never,
};

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(harmos_domain::Message, Clone, Debug, Default)]
#[harmos_path(::harmos_operations)]
pub(crate) struct Payload {
    text: String,
    optional: Option<u32>,
    values: Vec<i64>,
}

#[derive(::harmos_domain::Message, Debug, Default)]
#[harmos_path(::harmos_operations)]
#[derive(::harmos_operations::Request)]
#[request(response = Payload)]
#[derive(Clone)]
pub(crate) struct ReadOperation {
    text: String,
    optional: Option<u32>,
    values: Vec<i64>,
}

pub(crate) static READ_OPERATION_DESCRIPTION: ::harmos_operations::operations::WireDeclaration =
    ::harmos_operations::operations::WireDeclaration {
        visibility: ::harmos_operations::operations::Visibility::Public,
        grpc: Some(::harmos_operations::operations::Grpc::new("test.host.v1", "Shapes", "Read")),
        ..::harmos_operations::operations::WireDeclaration::request::<ReadOperation>("read", POLICY)
    };

pub(crate) const READ_OPERATION_OPERATION: ::harmos_operations::operations::OperationSpec<ReadOperation> =
    ::harmos_operations::operations::OperationSpec::<ReadOperation>::new(&READ_OPERATION_DESCRIPTION);

#[derive(::harmos_domain::Message, Debug, Default)]
#[harmos_path(::harmos_operations)]
#[derive(::harmos_operations::Request)]
#[request(response = Payload, input = Payload, output = Payload)]
#[derive(Clone)]
pub(crate) struct ExchangeOperation {
    text: String,
    optional: Option<u32>,
    values: Vec<i64>,
}

pub(crate) static EXCHANGE_OPERATION_DESCRIPTION: ::harmos_operations::operations::WireDeclaration =
    ::harmos_operations::operations::WireDeclaration {
        visibility: ::harmos_operations::operations::Visibility::Public,
        grpc: Some(::harmos_operations::operations::Grpc::new("test.host.v1", "Shapes", "Exchange")),
        ..::harmos_operations::operations::WireDeclaration::request::<ExchangeOperation>("exchange", POLICY)
    };

pub(crate) const EXCHANGE_OPERATION_OPERATION: ::harmos_operations::operations::OperationSpec<ExchangeOperation> =
    ::harmos_operations::operations::OperationSpec::<ExchangeOperation>::new(&EXCHANGE_OPERATION_DESCRIPTION);

#[derive(::harmos_domain::Message, Debug, Default)]
#[harmos_path(::harmos_operations)]
#[derive(::harmos_operations::Request)]
#[request(response = Payload, input = Payload)]
#[derive(Clone)]
pub(crate) struct UploadOperation {
    text: String,
    optional: Option<u32>,
    values: Vec<i64>,
}

pub(crate) static UPLOAD_OPERATION_DESCRIPTION: ::harmos_operations::operations::WireDeclaration =
    ::harmos_operations::operations::WireDeclaration {
        visibility: ::harmos_operations::operations::Visibility::Public,
        grpc: Some(::harmos_operations::operations::Grpc::new("test.host.v1", "Shapes", "Upload")),
        ..::harmos_operations::operations::WireDeclaration::request::<UploadOperation>("upload", POLICY)
    };

pub(crate) const UPLOAD_OPERATION_OPERATION: ::harmos_operations::operations::OperationSpec<UploadOperation> =
    ::harmos_operations::operations::OperationSpec::<UploadOperation>::new(&UPLOAD_OPERATION_DESCRIPTION);

#[derive(::harmos_domain::Message, Debug, Default)]
#[harmos_path(::harmos_operations)]
#[derive(::harmos_operations::Request)]
#[request(response = Payload, output = Payload)]
#[derive(Clone)]
pub(crate) struct DownloadOperation {
    text: String,
    optional: Option<u32>,
    values: Vec<i64>,
}

pub(crate) static DOWNLOAD_OPERATION_DESCRIPTION: ::harmos_operations::operations::WireDeclaration =
    ::harmos_operations::operations::WireDeclaration {
        visibility: ::harmos_operations::operations::Visibility::Public,
        grpc: Some(::harmos_operations::operations::Grpc::new("test.host.v1", "Shapes", "Download")),
        ..::harmos_operations::operations::WireDeclaration::request::<DownloadOperation>("download", POLICY)
    };

pub(crate) const DOWNLOAD_OPERATION_OPERATION: ::harmos_operations::operations::OperationSpec<DownloadOperation> =
    ::harmos_operations::operations::OperationSpec::<DownloadOperation>::new(&DOWNLOAD_OPERATION_DESCRIPTION);

#[derive(::harmos_domain::Message, Debug)]
#[harmos_path(::harmos_operations)]
#[derive(::harmos_operations::Request)]
#[request(response = AnnotatedOperation)]
#[derive(Clone, PartialEq)]
pub(crate) struct AnnotatedOperation {
    identifier: harmos_domain::Identifier,
    metadata: harmos_domain::Metadata,
    value: harmos_domain::Value,
    optional: Option<harmos_domain::Value>,
    values: Vec<harmos_domain::Value>,
}

pub(crate) static ANNOTATED_OPERATION_DESCRIPTION: ::harmos_operations::operations::WireDeclaration =
    ::harmos_operations::operations::WireDeclaration {
        visibility: ::harmos_operations::operations::Visibility::Public,
        grpc: Some(::harmos_operations::operations::Grpc::new("test.host.v1", "Portable", "Annotate")),
        ..::harmos_operations::operations::WireDeclaration::request::<AnnotatedOperation>("annotate", POLICY)
    };

pub(crate) const ANNOTATED_OPERATION_OPERATION: ::harmos_operations::operations::OperationSpec<AnnotatedOperation> =
    ::harmos_operations::operations::OperationSpec::<AnnotatedOperation>::new(&ANNOTATED_OPERATION_DESCRIPTION);

#[derive(::harmos_domain::Message, Debug)]
#[harmos_path(::harmos_operations)]
#[derive(::harmos_operations::Request)]
#[request(response = Delivered)]
#[derive(Clone, PartialEq)]
pub(crate) struct EnvelopeOperation {
    pub(crate) inner: Box<AnnotatedOperation>,
    pub(crate) sequence: u64,
}

pub(crate) static ENVELOPE_OPERATION_DESCRIPTION: ::harmos_operations::operations::WireDeclaration =
    ::harmos_operations::operations::WireDeclaration {
        visibility: ::harmos_operations::operations::Visibility::Public,
        grpc: Some(::harmos_operations::operations::Grpc::new("test.host.v1", "Boxed", "Wrap")),
        ..::harmos_operations::operations::WireDeclaration::request::<EnvelopeOperation>("wrap", POLICY)
    };

pub(crate) const ENVELOPE_OPERATION_OPERATION: ::harmos_operations::operations::OperationSpec<EnvelopeOperation> =
    ::harmos_operations::operations::OperationSpec::<EnvelopeOperation>::new(&ENVELOPE_OPERATION_DESCRIPTION);

/* === Enums === */

static ROUTES_CATALOG_DECLARATIONS: [harmos_operations::catalog::Node<harmos_operations::operations::WireDeclaration>; 4] = [
    harmos_operations::catalog::Node::Leaf(*READ_OPERATION_OPERATION.declaration),
    harmos_operations::catalog::Node::Leaf(*EXCHANGE_OPERATION_OPERATION.declaration),
    harmos_operations::catalog::Node::Leaf(*UPLOAD_OPERATION_OPERATION.declaration),
    harmos_operations::catalog::Node::Leaf(*DOWNLOAD_OPERATION_OPERATION.declaration),
];
static ROUTES_CATALOG_CALLEES: [harmos_operations::catalog::Node<&'static [harmos_operations::operations::WireDeclaration]>; 4] = [
    harmos_operations::catalog::Node::Leaf(READ_OPERATION_OPERATION.callees),
    harmos_operations::catalog::Node::Leaf(EXCHANGE_OPERATION_OPERATION.callees),
    harmos_operations::catalog::Node::Leaf(UPLOAD_OPERATION_OPERATION.callees),
    harmos_operations::catalog::Node::Leaf(DOWNLOAD_OPERATION_OPERATION.callees),
];

pub(crate) const ROUTES_CATALOG: harmos_operations::execution::operations::CatalogDescription =
    harmos_operations::execution::operations::CatalogDescription::new(
        concat!(module_path!(), "::Routes"),
        &ROUTES_CATALOG_DECLARATIONS,
        &ROUTES_CATALOG_CALLEES,
        None,
    );

static PORTABLE_CATALOG_DECLARATIONS: [harmos_operations::catalog::Node<harmos_operations::operations::WireDeclaration>; 1] =
    [harmos_operations::catalog::Node::Leaf(*ANNOTATED_OPERATION_OPERATION.declaration)];
static PORTABLE_CATALOG_CALLEES: [harmos_operations::catalog::Node<&'static [harmos_operations::operations::WireDeclaration]>; 1] =
    [harmos_operations::catalog::Node::Leaf(ANNOTATED_OPERATION_OPERATION.callees)];

pub(crate) const PORTABLE_CATALOG: harmos_operations::execution::operations::CatalogDescription =
    harmos_operations::execution::operations::CatalogDescription::new(
        concat!(module_path!(), "::Portable"),
        &PORTABLE_CATALOG_DECLARATIONS,
        &PORTABLE_CATALOG_CALLEES,
        None,
    );

#[derive(harmos_domain::Message, Debug)]
#[harmos_path(::harmos_operations)]
#[derive(Clone, PartialEq, Default)]
pub(crate) enum Delivered {
    #[default]
    Missing,
    Boxed(Box<AnnotatedOperation>),
}

static BOXED_CATALOG_DECLARATIONS: [harmos_operations::catalog::Node<harmos_operations::operations::WireDeclaration>; 1] =
    [harmos_operations::catalog::Node::Leaf(*ENVELOPE_OPERATION_OPERATION.declaration)];
static BOXED_CATALOG_CALLEES: [harmos_operations::catalog::Node<&'static [harmos_operations::operations::WireDeclaration]>; 1] =
    [harmos_operations::catalog::Node::Leaf(ENVELOPE_OPERATION_OPERATION.callees)];

pub(crate) const BOXED_CATALOG: harmos_operations::execution::operations::CatalogDescription =
    harmos_operations::execution::operations::CatalogDescription::new(
        concat!(module_path!(), "::Boxed"),
        &BOXED_CATALOG_DECLARATIONS,
        &BOXED_CATALOG_CALLEES,
        None,
    );

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

pub(crate) fn annotated() -> AnnotatedOperation {
    use harmos_domain::{Identifier, Metadata, Value};
    let mut metadata = Metadata::definition(Identifier::new("device.reading").unwrap(), "Reading", None, ["lab"]);
    metadata.attributes.insert("channel".into(), Value::Unsigned(1));
    AnnotatedOperation {
        identifier: Identifier::new("device").unwrap(),
        metadata,
        value: Value::Array(vec![Value::Text("x".into()), Value::Null]),
        optional: Some(Value::Number(2.5)),
        values: vec![Value::Bool(true), Value::Integer(-1)],
    }
}

/* === Private Functions === */

/* === Tests === */
