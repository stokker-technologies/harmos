/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Descriptor Fingerprint Contract Stories

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use prost::Message;
use prost_types::{FileOptions, MessageOptions};
use sha2::{Digest, Sha256};

// Local Imports
use super::support;
use harmos_protocol::model;
use harmos_protocol::schema;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */

#[test]
fn fingerprints_follow_the_message_graph_instead_of_catalog_composition() {
    // Compute A Consumer's Fingerprint From Its Own Definitions
    let types = support::types();
    let fingerprint = schema::fingerprint("fixture.echo", &types, "fixture.Value", "fixture.Value").unwrap();

    // Preserve The Original Minimal Fixture Hash Formula
    let minimal = schema::message_types(&types, "fixture.Value").unwrap();
    let mut bytes = b"fixture.echo\0".to_vec();
    bytes.extend(minimal.encode_to_vec());
    bytes.extend(minimal.encode_to_vec());
    assert_eq!(fingerprint, Sha256::digest(bytes).to_vec());
    assert_eq!(minimal.file[0].message_type.len(), 1);

    // Admit The Same Contract From A Merged Catalog With Compiler Metadata
    let mut merged = types.clone();
    merged.file[0].message_type.reverse();
    merged.file[0].source_code_info = Some(Default::default());
    merged.file[0].options = Some(FileOptions {
        java_package: Some("compiler.generated".into()),
        ..Default::default()
    });
    merged.file[0].message_type[1].field[0].json_name = Some("value".into());
    assert_eq!(fingerprint, schema::fingerprint("fixture.echo", &merged, ".fixture.Value", "fixture.Value").unwrap());

    // Preserve Message Options In The Fingerprint
    merged.file[0].message_type[1].options = Some(MessageOptions {
        deprecated: Some(true),
        ..Default::default()
    });
    assert_ne!(fingerprint, schema::fingerprint("fixture.echo", &merged, "fixture.Value", "fixture.Value").unwrap());
    merged.file[0].message_type[1].options = None;

    // Detect A Changed Wire Definition Or Operation Identity
    merged.file[0].message_type[1].field[0].r#type = Some(9);
    assert_ne!(fingerprint, schema::fingerprint("fixture.echo", &merged, "fixture.Value", "fixture.Value").unwrap());
    assert_ne!(fingerprint, schema::fingerprint("fixture.other", &types, "fixture.Value", "fixture.Value").unwrap());

    // Traverse Recursive And Imported Types Without Duplicating Definitions
    let recursive = schema::message_types(&types, "fixture.Node").unwrap();
    assert_eq!(recursive.file.len(), 2);
    assert_eq!(recursive.file[0].message_type.len(), 2);
    assert_eq!(recursive.file[0].message_type[0].name.as_deref(), Some("Node"));
    assert_eq!(recursive.file[1].enum_type[0].name.as_deref(), Some("Status"));
    let mut reordered = types.clone();
    reordered.file.reverse();
    assert_eq!(recursive, schema::message_types(&reordered, "fixture.Node").unwrap());

    // Reject Missing References And Ambiguous Schema Identity
    let mut broken = types.clone();
    broken.file[0].message_type[1].field[0].type_name = Some(".fixture.Missing".into());
    assert!(schema::message_types(&broken, "fixture.Node").is_err());
    broken.file.push(types.file[0].clone());
    assert!(schema::message_types(&broken, "fixture.Value").is_err());

    // The Catalog Digest Covers Changes And Ignores Its Own Advertised Value
    let mut catalog = model::Declarations { types: Some(types), ..Default::default() };
    let digest = schema::declarations_digest(&catalog);
    catalog.digest = digest.clone();
    assert_eq!(schema::declarations_digest(&catalog), digest);
    catalog.types = Some(merged);
    assert_ne!(schema::declarations_digest(&catalog), digest);
}

#[test]
fn pool_projections_match_projections_of_the_same_files() {
    // Project Every Protocol Message Both From the Live Pool and From a Copied Descriptor Set
    let pool = <model::ReadCut as prost_reflect::ReflectMessage>::descriptor(&model::ReadCut::default()).parent_pool().clone();
    let types = prost_types::FileDescriptorSet {
        file: pool.file_descriptor_protos().cloned().collect(),
    };

    // The Pool Projection Copies Only What It Selects, So Both Encode to the Same Bytes
    for message in pool.all_messages() {
        let copied = schema::message_types(&types, message.full_name()).unwrap();
        let read = schema::pool_message_types(&pool, message.full_name()).unwrap();
        assert_eq!(copied.encode_to_vec(), read.encode_to_vec(), "{}", message.full_name());
    }
}
