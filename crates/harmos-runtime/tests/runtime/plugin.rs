/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/* === Imports === */

use harmos_protocol::model::Declarations;
use harmos_protocol::plugin::GuestRegistration;

// Standard Library Imports

// Third Party Imports
use serde_json::json;
// Local Imports
use harmos_operations::Registrar;
use harmos_packaging::bundle::Source;
use harmos_runtime::bundle::{Bundle, Executable, Facility, Identity, Limits};
use prost::Message;

/* === Private Functions === */

fn identity() -> Identity {
    Identity {
        name: "cargo_plugin".into(),
        version: "2.3.4".parse().unwrap(),
        description: "Cargo description".into(),
        package: harmos_runtime::bundle::PackageMetadata {
            authors: vec!["Author <author@example.test>".into()],
            license: Some("Apache-2.0".into()),
            repository: Some("https://example.test/source".into()),
            homepage: Some("https://example.test".into()),
            documentation: Some("https://example.test/docs".into()),
            keywords: vec!["measurement".into()],
            categories: vec!["science".into()],
        },
    }
}

fn executable(facility: Facility) -> Executable {
    let mut registrar = Registrar::new();
    registrar.register("zeta.catalog", 1, &json!({"suite":"probe"})).unwrap();
    registrar.register("alpha.catalog", 2, &json!([1, 2])).unwrap();
    Executable {
        facility,
        target: "test-target".into(),
        registrations: if facility == Facility::Guest { registrar.finish() } else { Vec::new() },
    }
}

fn guest() -> Vec<u8> {
    let mut catalog = Declarations::default();
    catalog.digest = harmos_protocol::schema::declarations_digest(&catalog);
    let registration = GuestRegistration {
        id: "guest_fixture".into(),
        version: "1.0.0".into(),
        declarations: Some(catalog),
        ..Default::default()
    };
    let mut section = Vec::new();
    let name = harmos_runtime::bundle::GUEST_METADATA_SECTION;
    prost::encoding::encode_varint(name.len() as u64, &mut section);
    section.extend_from_slice(name.as_bytes());
    section.extend(registration.encode_to_vec());
    let mut bytes = b"\0asm\x0d\0\x01\0".to_vec();
    bytes.push(0);
    prost::encoding::encode_varint(section.len() as u64, &mut bytes);
    bytes.extend(section);
    bytes
}

fn asset() -> Bundle {
    harmos_packaging::bundle::build(
        identity(),
        &[Source {
            path: "files/data",
            bytes: b"abc",
            executable: None,
        }],
        None,
        Limits::default(),
    )
    .unwrap()
}

fn archive(manifest: &[u8], entries: &[(&str, &[u8], tar::EntryType)]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (name, bytes, kind) in std::iter::once(("manifest.json", manifest, tar::EntryType::Regular)).chain(entries.iter().copied()) {
        let mut header = tar::Header::new_ustar();
        header.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
        header.set_entry_type(kind);
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        header.set_uid(0);
        header.set_gid(0);
        header.set_mtime(0);
        header.set_cksum();
        builder.append(&header, bytes).unwrap();
    }
    builder.into_inner().unwrap()
}

/* === Tests === */

#[test]
fn independent_files_roundtrip() {
    // Build Independent Native and Guest Files
    let staging = tempfile::tempdir().unwrap();
    let marker = staging.path().join("executed");
    let native = format!("#!/bin/sh\nprintf executed > '{}'\nexit 73\n", marker.display()).into_bytes();
    let guest = guest();
    let sources = [
        Source {
            path: "files/icon.svg",
            bytes: b"<svg/>",
            executable: None,
        },
        Source {
            path: "bin/probe",
            bytes: &native,
            executable: Some(executable(Facility::Sidecar)),
        },
        Source {
            path: "guests/tool.wasm",
            bytes: &guest,
            executable: Some(executable(Facility::Guest)),
        },
    ];
    let bundle = harmos_packaging::bundle::build(identity(), &sources, None, Limits::default()).unwrap();

    // Source Order Does Not Change the Archive
    let reversed = [
        Source {
            path: sources[2].path,
            bytes: sources[2].bytes,
            executable: sources[2].executable.clone(),
        },
        Source {
            path: sources[1].path,
            bytes: sources[1].bytes,
            executable: sources[1].executable.clone(),
        },
        Source {
            path: sources[0].path,
            bytes: sources[0].bytes,
            executable: None,
        },
    ];
    assert_eq!(bundle.bytes(), harmos_packaging::bundle::build(identity(), &reversed, None, Limits::default()).unwrap().bytes());

    // Inspection Preserves Each File and Its Declaration
    let inspected = Bundle::inspect(bundle.bytes(), Limits::default()).unwrap();
    assert_eq!(inspected.manifest().identity, identity());
    assert!(inspected.declaration("bin/probe").is_none());
    assert_eq!(inspected.declaration("guests/tool.wasm"), Some(&harmos_runtime::bundle::guest_registration(&guest).unwrap()));
    let manifest = serde_json::to_value(inspected.manifest()).unwrap();
    assert!(manifest["files"][0]["executable"].get("declaration").is_none());
    for source in &sources {
        assert_eq!(inspected.file(source.path), Some(source.bytes));
        let file = inspected.manifest().files.iter().find(|file| file.path == source.path).unwrap();
        assert_eq!(file.executable, source.executable);
    }
    let extracted = inspected.extract(staging.path()).unwrap();

    // Extraction Preserves Permissions and Never Executes Native Code
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(extracted.path()).unwrap().permissions().mode() & 0o777, 0o700);
        for (path, mode) in [("bin/probe", 0o755), ("guests/tool.wasm", 0o644), ("files/icon.svg", 0o644)] {
            assert_eq!(std::fs::metadata(extracted.path().join(path)).unwrap().permissions().mode() & 0o777, mode);
        }
    }
    for source in &sources {
        assert_eq!(std::fs::read(extracted.path().join(source.path)).unwrap(), source.bytes);
    }
    assert_eq!(std::fs::read(extracted.path().join("manifest.json")).unwrap(), serde_json::to_vec(inspected.manifest()).unwrap());
    assert!(!marker.exists(), "neither inspection nor extraction executes native code");

    // Dropping the Extraction Removes Its Owned Directory
    let path = extracted.path().to_owned();
    drop(extracted);
    assert!(!path.exists());
    assert!(inspected.extract(&staging.path().join("missing")).is_err());
}

#[test]
fn executable_owned_registrations() {
    // Native Catalogs Are Obtained Through Describe
    let native = b"Native Catalogs Are Described at Connection Time".to_vec();
    let export = executable(Facility::Sidecar);
    let build = |export: Executable| {
        harmos_packaging::bundle::build(
            identity(),
            &[Source {
                path: "bin/probe",
                bytes: &native,
                executable: Some(export),
            }],
            None,
            Limits::default(),
        )
    };
    let valid = build(export.clone()).unwrap();
    assert!(valid.declaration("bin/probe").is_none());

    // Protocol Identities May Contain Dots
    let mut dotted = identity();
    dotted.name = "measurement.sensor".into();
    let sources = [Source {
        path: "bin/probe",
        bytes: &native,
        executable: Some(export.clone()),
    }];
    let bundle = harmos_packaging::bundle::build(dotted.clone(), &sources, None, Limits::default()).unwrap();
    assert_eq!(Bundle::inspect(bundle.bytes(), Limits::default()).unwrap().manifest().identity, dotted);

    // Reject Invalid or Duplicated Registration Metadata
    for change in 0..4 {
        let mut invalid = executable(Facility::Sidecar);
        invalid.registrations = executable(Facility::Guest).registrations;
        match change {
            0 => invalid.registrations[0].schema = 0,
            1 => invalid.registrations[0].namespace = "INVALID".into(),
            2 => invalid.registrations[0].payload = b"[] trailing".to_vec(),
            _ => invalid.registrations.push(invalid.registrations[0].clone()),
        }
        assert!(build(invalid).is_err());
    }
    assert!(build(executable(Facility::Guest)).is_err());

    // One Executable Identity per Target
    let sources = [
        Source {
            path: "bin/one",
            bytes: &native,
            executable: Some(export.clone()),
        },
        Source {
            path: "bin/two",
            bytes: &native,
            executable: Some(export.clone()),
        },
    ];
    assert!(harmos_packaging::bundle::build(identity(), &sources, None, Limits::default()).is_err());
    let mut other_target = export.clone();
    other_target.target = "another-target".into();
    assert!(
        harmos_packaging::bundle::build(
            identity(),
            &[
                Source {
                    path: "bin/one",
                    bytes: &native,
                    executable: Some(export)
                },
                Source {
                    path: "bin/two",
                    bytes: &native,
                    executable: Some(other_target)
                },
            ],
            None,
            Limits::default()
        )
        .is_ok()
    );
    assert!(
        harmos_packaging::bundle::build(
            identity(),
            &[Source {
                path: "bin/missing",
                bytes: b"no declaration",
                executable: Some(executable(Facility::Sidecar))
            }],
            None,
            Limits::default()
        )
        .is_ok()
    );
}

#[test]
fn tampered_archives_refused() {
    // Reject File Inventory Drift
    let bundle = asset();
    let manifest = serde_json::to_vec(bundle.manifest()).unwrap();
    let ordinary = [("files/data", b"abc".as_slice(), tar::EntryType::Regular)];
    assert_eq!(archive(&manifest, &ordinary), bundle.bytes());
    for entries in [
        vec![],
        vec![("files/other", b"abc".as_slice(), tar::EntryType::Regular)],
        vec![("files/data", b"bad".as_slice(), tar::EntryType::Regular)],
        vec![("files/data", b"long".as_slice(), tar::EntryType::Regular)],
        vec![ordinary[0], ordinary[0]],
        vec![ordinary[0], ("extra", b"".as_slice(), tar::EntryType::Regular)],
    ] {
        assert!(Bundle::inspect(&archive(&manifest, &entries), Limits::default()).is_err());
    }
    // Reject Nonregular Entries
    for kind in [
        tar::EntryType::Symlink,
        tar::EntryType::Link,
        tar::EntryType::Directory,
        tar::EntryType::GNULongName,
        tar::EntryType::XGlobalHeader,
        tar::EntryType::XHeader,
        tar::EntryType::GNUSparse,
        tar::EntryType::Fifo,
    ] {
        assert!(Bundle::inspect(&archive(&manifest, &[("files/data", b"abc", kind)]), Limits::default()).is_err());
    }
    // Reject Corrupted Archive Bytes
    for mutate in 0..5 {
        let mut bytes = bundle.bytes().to_vec();
        match mutate {
            0 => bytes.push(0),
            1 => bytes.extend_from_slice(bundle.bytes()),
            2 => bytes.truncate(bytes.len() - 1),
            3 => bytes[512 + manifest.len()] = 1, // Nonzero TAR padding.
            _ => bytes[0] ^= 1,                   // Broken header checksum.
        }
        assert!(Bundle::inspect(&bytes, Limits::default()).is_err());
    }
    // Reject Manifest Tampering
    for field in ["schema", "size", "sha256", "path", "unknown"] {
        let mut value = serde_json::to_value(bundle.manifest()).unwrap();
        match field {
            "schema" => value["schema"] = json!(2),
            "size" => value["files"][0]["size"] = json!(u64::MAX),
            "sha256" => value["files"][0]["sha256"] = json!("0".repeat(64)),
            "path" => value["files"][0]["path"] = json!("missing"),
            _ => value["unknown"] = json!(true),
        }
        assert!(Bundle::inspect(&archive(&serde_json::to_vec(&value).unwrap(), &ordinary), Limits::default()).is_err());
    }
    // Reject Duplicate Fields and Impossible Entry Sizes
    let duplicated = String::from_utf8(manifest).unwrap().replacen("\"schema\":1", "\"schema\":1,\"schema\":1", 1);
    assert!(Bundle::inspect(&archive(duplicated.as_bytes(), &ordinary), Limits::default()).is_err());
    let mut impossible_size = bundle.bytes().to_vec();
    let mut header = tar::Header::from_byte_slice(&impossible_size[..512]).clone();
    header.set_size(u64::MAX);
    header.set_cksum();
    impossible_size[..512].copy_from_slice(header.as_bytes());
    assert!(Bundle::inspect(&impossible_size, Limits::default()).is_err());
}

#[test]
fn paths_stay_portable() {
    let bundle = asset();
    let manifest = serde_json::to_vec(bundle.manifest()).unwrap();
    for path in [
        "",
        "/absolute",
        "../parent",
        "a/../b",
        "./here",
        "a//b",
        "a\\b",
        "C:/data",
        "con.txt",
        "a/NUL",
        "trail.",
        "with space",
        "manifest.json",
        "MANIFEST.JSON/a",
        "unicode-é",
    ] {
        let sources = [Source { path, bytes: b"abc", executable: None }];
        assert!(harmos_packaging::bundle::build(identity(), &sources, None, Limits::default()).is_err(), "{path}");
        assert!(Bundle::inspect(&archive(&manifest, &[(path, b"abc", tar::EntryType::Regular)]), Limits::default()).is_err(), "{path}");
    }
    for paths in [["a", "a"], ["A", "a"], ["A", "a/b"], ["a/b", "a"]] {
        assert!(
            harmos_packaging::bundle::build(
                identity(),
                &paths.map(|path| Source { path, bytes: b"abc", executable: None }),
                None,
                Limits::default()
            )
            .is_err()
        );
    }
}

#[test]
fn inspection_bounds_inputs() {
    let bundle = asset();
    for limits in [
        Limits {
            archive_bytes: bundle.bytes().len() - 1,
            ..Limits::default()
        },
        Limits { manifest_bytes: 1, ..Limits::default() },
        Limits { file_bytes: 2, ..Limits::default() },
        Limits { total_file_bytes: 2, ..Limits::default() },
        Limits { files: 0, ..Limits::default() },
    ] {
        assert!(Bundle::inspect(bundle.bytes(), limits).is_err());
        assert!(
            harmos_packaging::bundle::build(
                identity(),
                &[Source {
                    path: "files/data",
                    bytes: b"abc",
                    executable: None
                }],
                None,
                limits
            )
            .is_err()
        );
    }
    let native = b"native".to_vec();
    let mut export = executable(Facility::Sidecar);
    export.registrations = executable(Facility::Guest).registrations;
    assert!(
        harmos_packaging::bundle::build(
            identity(),
            &[Source {
                path: "bin/probe",
                bytes: &native,
                executable: Some(export)
            }],
            None,
            Limits { registrations: 1, ..Limits::default() }
        )
        .is_err()
    );
    assert!(Bundle::inspect(&bundle.bytes()[..512], Limits::default()).is_err());
    let empty = harmos_packaging::bundle::build(identity(), &[], None, Limits::default()).unwrap();
    assert!(Bundle::inspect(empty.bytes(), Limits::default()).is_ok());
}

#[test]
fn oversized_files_name_their_size_and_the_fix() {
    let bytes = vec![0; 3 * 512 * 1024];
    let sources = [Source {
        path: "bin/example-plugin",
        bytes: &bytes,
        executable: None,
    }];
    let limits = Limits {
        file_bytes: 1024 * 1024,
        ..Limits::default()
    };
    let expected = "Bundle Plugin File `bin/example-plugin`: 1.5 MiB Exceeds the 1.0 MiB File Limit; \
                    Build With `--release` or Turn Off Dependency Debug Info With `[profile.dev.package.\"*\"] debug = false`";
    let refused = harmos_packaging::bundle::build(identity(), &sources, None, limits).err().unwrap();
    assert_eq!(refused.to_string(), expected);
    let bundle = harmos_packaging::bundle::build(identity(), &sources, None, Limits::default()).unwrap();
    assert_eq!(Bundle::inspect(bundle.bytes(), limits).err().unwrap().to_string(), expected);
}

#[test]
fn metadata_budgets_refuse_invalid_and_oversized_manifests() {
    let bundle = asset();
    let mut manifest = serde_json::to_value(bundle.manifest()).unwrap();
    manifest["files"][0]["size"] = json!("not an integer");
    let bytes = archive(&serde_json::to_vec(&manifest).unwrap(), &[]);
    Bundle::inspect(&bytes, Limits { files: 0, ..Limits::default() }).err().unwrap();

    manifest["files"][0]["executable"] = json!({"registrations":["not a registration"]});
    let bytes = archive(&serde_json::to_vec(&manifest).unwrap(), &[]);
    Bundle::inspect(&bytes, Limits { registrations: 0, ..Limits::default() }).err().unwrap();

    let manifest_bytes = serde_json::to_vec(bundle.manifest()).unwrap().len();
    let exact = Limits {
        manifest_bytes,
        archive_bytes: bundle.bytes().len(),
        file_bytes: 3,
        total_file_bytes: 3,
        files: 1,
        registrations: 0,
    };
    assert!(
        harmos_packaging::bundle::build(
            identity(),
            &[Source {
                path: "files/data",
                bytes: b"abc",
                executable: None
            }],
            None,
            exact
        )
        .is_ok()
    );
    assert!(Bundle::inspect(bundle.bytes(), exact).is_ok());

    let native = b"native".to_vec();
    let first = executable(Facility::Sidecar);
    let original = first.clone();
    let one = harmos_packaging::bundle::build(
        identity(),
        &[Source {
            path: "bin/one",
            bytes: &native,
            executable: Some(original),
        }],
        None,
        Limits::default(),
    )
    .unwrap();
    let one_manifest = serde_json::to_vec(one.manifest()).unwrap();
    let limit = one_manifest.len();
    let mut other = executable(Facility::Sidecar);
    other.target = "other-target".into();
    harmos_packaging::bundle::build(
        identity(),
        &[
            Source {
                path: "bin/one",
                bytes: &native,
                executable: Some(first),
            },
            Source {
                path: "bin/two",
                bytes: &native,
                executable: Some(other),
            },
        ],
        None,
        Limits {
            manifest_bytes: limit,
            ..Limits::default()
        },
    )
    .err()
    .unwrap();
}

#[test]
fn launch_manifest_roundtrip_and_validation() {
    // Preserve the Native Manifest Encoding When Launch Is Absent.
    let native = asset();
    let json = serde_json::to_value(native.manifest()).unwrap();
    assert!(json.get("launch").is_none());
    let decoded: harmos_runtime::bundle::Manifest = serde_json::from_value(json).unwrap();
    assert_eq!(&decoded, native.manifest());

    // A Launch Bundle Packs Only the Supplied Files and Keeps Arguments Literal.
    let launch = vec!["package-runner".into(), "run".into(), "$literal argument with spaces".into()];
    let sources = [Source {
        path: "main.script",
        bytes: b"plugin source",
        executable: None,
    }];
    let bundle = harmos_packaging::bundle::build(identity(), &sources, Some(&launch), Limits::default()).unwrap();
    let inspected = Bundle::inspect(bundle.bytes(), Limits::default()).unwrap();
    assert_eq!(inspected.manifest().launch.as_ref(), Some(&launch));
    assert_eq!(inspected.manifest().files.len(), 1);
    assert_eq!(inspected.file("main.script"), Some(b"plugin source".as_slice()));
    let json = serde_json::to_value(inspected.manifest()).unwrap();
    let decoded: harmos_runtime::bundle::Manifest = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(&decoded, inspected.manifest());

    // Creation and Untrusted Archive Inspection Reject Invalid Commands.
    for launch in [
        vec![],
        vec![""],
        vec!["/absolute/program"],
        vec!["C:\\program.exe"],
        vec!["\\server\\program"],
        vec!["../program"],
        vec!["bin/../../program"],
        vec!["bin\\..\\..\\program"],
    ] {
        let launch = launch.into_iter().map(String::from).collect::<Vec<_>>();
        assert!(harmos_packaging::bundle::build(identity(), &sources, Some(&launch), Limits::default()).is_err());
        let mut invalid = json.clone();
        invalid["launch"] = serde_json::json!(launch);
        assert!(serde_json::from_value::<harmos_runtime::bundle::Manifest>(invalid.clone()).is_err());
        let bytes = archive(&serde_json::to_vec(&invalid).unwrap(), &[("main.script", b"plugin source", tar::EntryType::Regular)]);
        assert!(Bundle::inspect(&bytes, Limits::default()).is_err());
    }

    // Unknown Entries Still Refuse Decoding.
    let mut unknown = json;
    unknown["environment"] = serde_json::json!({"NAME": "value"});
    assert!(serde_json::from_value::<harmos_runtime::bundle::Manifest>(unknown).is_err());

    // Launch Metadata Observes the Existing Manifest Budget.
    let exact = serde_json::to_vec(bundle.manifest()).unwrap().len();
    assert!(
        harmos_packaging::bundle::build(
            identity(),
            &sources,
            Some(&launch),
            Limits {
                manifest_bytes: exact,
                ..Limits::default()
            }
        )
        .is_ok()
    );
    assert!(
        harmos_packaging::bundle::build(
            identity(),
            &sources,
            Some(&launch),
            Limits {
                manifest_bytes: exact - 1,
                ..Limits::default()
            }
        )
        .is_err()
    );
}
