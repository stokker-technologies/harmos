/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

#[derive(facade::Message, Debug, Default)]
#[harmos_path(::facade::__harmos)]
#[derive(facade::Request, Clone)]

struct Export {}
static DESCRIPTION: facade::__harmos::operations::WireDeclaration = facade::__harmos::operations::WireDeclaration::request::<Export>("test.export", facade::__harmos::model::operations::lifecycle::POLICY);
const SPEC: facade::__harmos::operations::OperationSpec<Export> = facade::__harmos::operations::OperationSpec::new(&DESCRIPTION);
#[cfg(not(feature = "mismatched_payload"))]
async fn export(_: Export, _: facade::__harmos::operations::FunctionContext<Export>) -> Result<facade::__harmos::Response<()>, std::convert::Infallible> { Ok(().into()) }
#[cfg(feature = "mismatched_payload")]
async fn export(_: Export, _: facade::__harmos::operations::FunctionContext<Export>) -> Result<facade::__harmos::Response<u64>, std::convert::Infallible> { Ok(0.into()) }
fn main() {
 let entry = facade::__harmos::operations::Operation::function(SPEC, &[], export, |_| facade::__harmos::operations::FailureKind::Permanent).unwrap();
 let nested = facade::__harmos::operations::Catalog { operations: vec![entry], ..Default::default() };
 assert_eq!(nested.operations.len(), 1);
 assert_eq!(nested.operations[0].definition.id.as_str(), "test.export");
}
