/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Register the Storage Operation Families.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports
use crate::execution::operations;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

pub fn storage_catalog() -> operations::Catalog {
    operations::Catalog {
        name: "harmos.storage",
        operations: vec![
            operations::OperationFactory::native::<super::CopyBackend>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::DisposeBackend>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::DeleteScope>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::DeleteObject>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::Mutate>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::CreateFileProduction>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::GetFileProduction>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::ListFileProductions>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::AppendFileBytes>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::CreateFileWriter>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::PublishFileProduction>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::DeleteFileProduction>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::GetFileBytes>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::GetIndexDefinition>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::SetIndexDefinition>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::GetProjectionDefinition>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::SetProjectionDefinition>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::ListRows>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::Capabilities>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::CreateSnapshot>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::RetainSnapshot>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::DeleteSnapshot>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::ListColumnRows>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::ListIndexEntries>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::AdvanceProjection>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::GetProjectionStatus>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::ListProjectionRows>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::GetObject>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::SetObject>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::AppendRecords>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::AppendSamples>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::AppendObjectRevisions>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::WatchRows>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::WatchFileBytes>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::WatchFileProduction>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::WatchDirectoryEntries>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::GetFileHash>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::CaptureFile>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::ListDirectoryEntries>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::Info>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::DeleteFile>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::SetSchema>().expect("native storage declaration"),
            operations::OperationFactory::native::<super::GetSchema>().expect("native storage declaration"),
        ],
        services: vec![],
    }
}

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use crate::builtins_catalog;
    use crate::operations::{ReplaySafety, RetryPolicy};

    #[test]
    fn registered_operation_policies_match_replay_safety() {
        let catalog = builtins_catalog();
        assert!(!catalog.operations.is_empty());
        for operation in catalog.operations {
            let definition = operation.definition;
            assert!(definition.policy.validate().is_ok(), "{} has an invalid policy", definition.id);
            assert!(
                definition.replay != ReplaySafety::Unknown || definition.policy.retries == RetryPolicy::Never,
                "{}: declare replay safety or disable retries",
                definition.id
            );
        }
    }
}
