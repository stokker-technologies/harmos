/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Built-In File Service Every Plugin Serves to Its Host as Protected Operations, After Its Own.

/* === Imports === */

// Standard Library Imports
#include <algorithm>
#include <chrono>
#include <filesystem>
#include <fstream>
#include <optional>
#include <regex>
#include <stdexcept>
#include <string>
#include <vector>

// Third Party Imports

// Local Imports
#include "harmos/harmos.hpp"
#include "harmos/plugin/v1/files.pb.h"

namespace fs = std::filesystem;
using ::harmos::plugin::v1::FilesListRequest;
using ::harmos::plugin::v1::FilesListResponse;
using ::harmos::plugin::v1::FilesReadRequest;
using ::harmos::plugin::v1::FilesReadResponse;

/* === Macros === */

/* === Constants === */

/* === Types === */

/* === Classes === */

/* === Templates === */

/* === Public Functions === */

/* === Private Functions === */

namespace {

fs::path local(const std::string &path) {
  return fs::path(std::u8string(path.begin(), path.end()));
}

std::string text(const fs::path &path) {
  const auto bytes = path.u8string();
  return std::string(bytes.begin(), bytes.end());
}

// `*` and `?` Stay Within a Segment, `**` Crosses Segments When It Is One, `{a,b}` Alternates.
std::regex pattern(const std::string &glob) {
  std::string expression = "^";
  int alternatives = 0;
  for (std::size_t index = 0; index < glob.size(); ++index) {
    const char character = glob[index];
    const bool segment = index == 0 || glob[index - 1] == '/';
    const auto closing = glob.find(']', index + 1);
    if (character == '*' && index + 1 < glob.size() && glob[index + 1] == '*') {
      if (segment && index + 2 == glob.size()) {
        expression += ".*";
      } else if (segment && glob[index + 2] == '/') {
        expression += "(?:.*/)?";
        ++index;
      } else {
        expression += "[^/]*";
      }
      ++index;
    } else if (character == '{' || (alternatives > 0 && (character == '}' || character == ','))) {
      alternatives += character == '{' ? 1 : character == '}' ? -1 : 0;
      expression += character == '{' ? "(?:" : character == '}' ? ")" : "|";
    } else if (character == '[' && closing != std::string::npos) {
      auto members = glob.substr(index + 1, closing - index - 1);
      if (!members.empty() && (members[0] == '!' || members[0] == '^'))
        members[0] = '^';
      expression += "[" + members + "]";
      index = closing;
    } else if (character == '*' || character == '?') {
      expression += character == '*' ? "[^/]*" : "[^/]";
    } else {
      if (std::string("\\^$.|+()[]{}").find(character) != std::string::npos)
        expression += '\\';
      expression += character;
    }
  }
  return std::regex(expression + "$");
}

// The Platform Exposes No Portable File Identity, So the Host Fingerprints Content Instead.
std::optional<::harmos::SourceFile> row(const fs::path &path, std::string relative) {
  std::error_code error;
  if (!fs::is_regular_file(fs::symlink_status(path, error)) || error)
    return std::nullopt;
  const auto size = fs::file_size(path, error);
  const auto written = fs::last_write_time(path, error);
  if (error)
    return std::nullopt;
  const auto modified = std::chrono::system_clock::now() +
                        std::chrono::duration_cast<std::chrono::system_clock::duration>(written - fs::file_time_type::clock::now());
  const auto nanoseconds = std::chrono::duration_cast<std::chrono::nanoseconds>(modified.time_since_epoch()).count();
  ::harmos::SourceFile file;
  file.set_path(std::move(relative));
  file.set_size(size);
  file.mutable_modified()->set_seconds(nanoseconds / 1000000000);
  file.mutable_modified()->set_nanos(static_cast<int>(nanoseconds % 1000000000));
  return file;
}

// Globs Match Slash-Relative Paths as globset Does; Links Are Never Followed and a Missing Root Selects Nothing.
FilesListResponse list_files(harmos::plugin::Context &, FilesListRequest request) {
  FilesListResponse response;
  const auto root = local(request.root());
  if (request.include().empty()) {
    if (auto file = row(root, ""))
      *response.add_files() = std::move(*file);
    return response;
  }
  std::vector<std::regex> patterns;
  bool recursive = false;
  for (const auto &glob : request.include()) {
    patterns.push_back(pattern(glob));
    recursive = recursive || glob.find('/') != std::string::npos || glob.find("**") != std::string::npos;
  }
  std::vector<::harmos::SourceFile> files;
  std::vector<std::string> directories{""};
  while (!directories.empty()) {
    const auto directory = directories.back();
    directories.pop_back();
    std::error_code error;
    for (fs::directory_iterator entries(directory.empty() ? root : root / local(directory), error), end; !error && entries != end;
         entries.increment(error)) {
      const auto &entry = *entries;
      const auto name = text(entry.path().filename());
      const auto path = directory.empty() ? name : directory + "/" + name;
      std::error_code kind;
      if (entry.is_symlink(kind))
        continue;
      if (entry.is_directory(kind)) {
        if (recursive)
          directories.push_back(path);
      } else if (std::any_of(patterns.begin(), patterns.end(), [&](const auto &glob) {
                   return std::regex_match(path, glob);
                 })) {
        if (auto file = row(entry.path(), path))
          files.push_back(std::move(*file));
      }
    }
  }
  std::sort(files.begin(), files.end(), [](const auto &left, const auto &right) {
    return left.path() < right.path();
  });
  for (auto &file : files)
    *response.add_files() = std::move(file);
  return response;
}

// Up to the Requested Length From the Offset; Fewer at the End of the File.
FilesReadResponse read_file(harmos::plugin::Context &, FilesReadRequest request) {
  const auto path = local(request.path());
  std::ifstream stream(path, std::ios::binary);
  if (!stream)
    throw std::runtime_error("Read " + request.path() + ": Open the File the Source Selected");
  std::error_code error;
  const std::uint64_t size = fs::file_size(path, error);
  const auto offset = error ? 0 : std::min<std::uint64_t>(request.offset(), size);
  std::string data(static_cast<std::size_t>(std::min<std::uint64_t>(request.length(), error ? 0 : size - offset)), '\0');
  stream.seekg(static_cast<std::streamoff>(offset));
  stream.read(data.data(), static_cast<std::streamsize>(data.size()));
  data.resize(static_cast<std::size_t>(stream.gcount()));
  FilesReadResponse response;
  response.set_data(std::move(data));
  return response;
}

} // namespace

std::vector<harmos::plugin::detail::OperationDefinition> harmos::plugin::Plugin::files() const {
  return {
      Operation<FilesListRequest, FilesListResponse>(id_ + ".files.list", VISIBILITY_PROTECTED, list_files).definition,
      Operation<FilesReadRequest, FilesReadResponse>(id_ + ".files.read", VISIBILITY_PROTECTED, read_file).definition,
  };
}

/* === Entry Point === */
