/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Every Plugin Serves Its Files to Its Host.

/* === Imports === */

// Standard Library Imports
#include <filesystem>
#include <fstream>
#include <string>
#include <vector>

// Third Party Imports
#include <catch2/catch_test_macros.hpp>
#include <grpcpp/grpcpp.h>

// Local Imports
#include "harmos/harmos.hpp"
#include "harmos/plugin/v1/files.pb.h"
#include "harmos/plugin/v1/instance.grpc.pb.h"

using grpc::ClientContext;
using grpc::CreateChannel;
using grpc::InsecureChannelCredentials;
using harmos::plugin::Plugin;
using harmos::plugin::v1::FilesListRequest;
using harmos::plugin::v1::FilesListResponse;
using harmos::plugin::v1::FilesReadRequest;
using harmos::plugin::v1::FilesReadResponse;
using harmos::plugin::v1::Instance;
using harmos::plugin::v1::InstanceInvokeRequest;
using harmos::plugin::v1::InstanceInvokeResponse;
using std::string;
using std::vector;
namespace fs = std::filesystem;

/* === Macros === */

/* === Constants === */

/* === Types === */

/* === Classes === */

/* === Templates === */

/* === Public Functions === */

TEST_CASE("The Host Lists and Reads Files on the Plugin's Machine") {
  // Lay Out the Plugin's Files
  const auto root = fs::temp_directory_path() / "harmos-cpp-files";
  fs::remove_all(root);
  fs::create_directories(root / "data" / "deeper");
  for (const string path : {"a.json", "Data.json", "data/sample.bin", "data/deeper/sample.txt", "data/deeper/b.json"})
    std::ofstream(root / path, std::ios::binary) << path;

  // The Service Follows the Plugin's Own Operations as Protected Declarations
  Plugin plugin("reader", "1.0.0");
  const auto declarations = plugin.declarations();
  REQUIRE(declarations.operations_size() == 2);
  REQUIRE(declarations.operations(0).id() == "reader.files.list");
  REQUIRE(declarations.operations(1).id() == "reader.files.read");
  REQUIRE(declarations.operations(1).visibility() == harmos::VISIBILITY_PROTECTED);

  // Invoke Through the Instance Carrier as the Host Does
  auto listener = plugin.start("127.0.0.1:0");
  auto stub = Instance::NewStub(CreateChannel(listener.address(), InsecureChannelCredentials()));
  const auto call = [&](const string &operation, const google::protobuf::Message &request) {
    ClientContext context;
    auto stream = stub->Invoke(&context);
    InstanceInvokeRequest opening;
    opening.mutable_request()->set_operation(operation);
    opening.mutable_request()->set_invocation("files");
    opening.mutable_request()->set_attempt(1);
    opening.mutable_request()->set_payload(request.SerializeAsString());
    REQUIRE(stream->Write(opening));
    REQUIRE(stream->WritesDone());
    InstanceInvokeResponse frame;
    REQUIRE(stream->Read(&frame));
    REQUIRE(frame.response().has_payload());
    while (stream->Read(&frame)) {
    }
    REQUIRE(stream->Finish().ok());
    return frame.response().payload();
  };
  const auto paths = [&](const vector<string> &globs) {
    FilesListRequest request;
    request.set_root(root.string());
    for (const auto &glob : globs)
      request.add_include(glob);
    FilesListResponse response;
    REQUIRE(response.ParseFromString(call("reader.files.list", request)));
    vector<string> found;
    for (const auto &file : response.files())
      found.push_back(file.path());
    return found;
  };

  // Globs Match Slash-Relative Paths Case-Sensitively, as globset Does
  REQUIRE(paths({"*.json"}) == vector<string>{"Data.json", "a.json"});
  REQUIRE(paths({"**/*.json"}) == vector<string>{"Data.json", "a.json", "data/deeper/b.json"});
  REQUIRE(paths({"data/**/sample.*"}) == vector<string>{"data/deeper/sample.txt", "data/sample.bin"});
  REQUIRE(paths({"data/**/*.{bin,txt}"}) == vector<string>{"data/deeper/sample.txt", "data/sample.bin"});
  REQUIRE(paths({"data.json", "**/a.json/extra"}).empty());

  // A Range Stops at the End of the File
  FilesReadRequest read;
  read.set_path((root / "a.json").string());
  read.set_offset(2);
  read.set_length(10);
  FilesReadResponse response;
  REQUIRE(response.ParseFromString(call("reader.files.read", read)));
  REQUIRE(response.data() == "json");
  listener.close();
  fs::remove_all(root);
}

/* === Private Functions === */

/* === Entry Point === */
