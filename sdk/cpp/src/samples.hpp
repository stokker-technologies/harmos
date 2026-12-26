/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

#pragma once

/* === Imports === */

// Standard Library Imports
#include <cstddef>
#include <limits>

// Third Party Imports

// Local Imports
#include "columns.hpp"
#include "duplex.hpp"
#include "invocation.hpp"

/* === Macros === */

/* === Constants === */

/* === Types === */

/* === Classes === */

namespace harmos::plugin::detail {
class PublicationCall final : public Duplex<plugin::v1::InstanceSamplesRequest, plugin::v1::InstanceSamplesResponse> {
public:
  // `message_bytes` Bounds Every Encoded Response, So Window Answers Split to Fit It.
  PublicationCall(const std::vector<StreamDefinition> &streams, const std::map<std::string, std::string> &requirements,
                  const std::string &plugin, std::size_t message_bytes)
      : streams_(streams), state_(std::make_shared<Invocation>()), message_bytes_(message_bytes) {
    state_->window_scoped = true;
    state_->requirements = requirements;
    state_->plugin = plugin;
    state_->emit = [this](plugin::v1::InstanceInvokeResponse frame) {
      std::lock_guard lock(window_mutex_);
      if (!state_->window_active)
        throw TransportError(3, "Send Samples Child: Call Children Only While Answering a Window");
      if (!state_->accepting_children && !frame.has_child_cancel())
        throw TransportError(3, "Send Samples Child: Call Children Before the Window Is Answered");
      plugin::v1::InstanceSamplesResponse samples;
      if (frame.has_child())
        *samples.mutable_child() = std::move(*frame.mutable_child());
      else if (frame.has_child_demand())
        *samples.mutable_child_demand() = frame.child_demand();
      else if (frame.has_child_cancel())
        *samples.mutable_child_cancel() = frame.child_cancel();
      else
        throw TransportError(3, "Send Samples Child: Send a Child Request, Demand or Cancel");
      write(std::move(samples));
    };
    read_next();
  }

  void settle_children() override {
    state_->settle_workers();
    if (sampling_) {
      sampling_ = false;
      Context context(state_);
      try {
        stream_->sampling->change(context, false);
      } catch (const std::exception &error) {
        end({grpc::StatusCode::INTERNAL, error.what()});
      }
    }
  }
  void closed() override {
    state_->close(std::make_exception_ptr(TransportError(1, "Sample: Demand Closed")));
  }

  void OnReadDone(bool ok) override {
    if (!ok) {
      end(stream_ ? grpc::Status::OK : grpc::Status(grpc::StatusCode::INVALID_ARGUMENT, "Sample: Open Must Be First"));
      closed();
      return;
    }
    if (!stream_) {
      if (!input.has_open()) {
        refuse("Open Must Be First");
        return;
      }
      for (const auto &stream : streams_)
        if (stream.declaration.id() == input.open().stream())
          stream_ = &stream;
      if (!stream_) {
        end({grpc::StatusCode::NOT_FOUND, "Sample: Unknown Stream"});
        return;
      }
      state_->request.set_scope(input.open().scope());
      state_->request.set_operation(input.open().stream());
      state_->request.set_attempt(1);
      if (stream_->producer) {
        worker = std::thread([this] {
          try {
            Context context(state_);
            stream_->producer(context, [this](std::string row, std::optional<google::protobuf::Timestamp> at) {
              if (at && !valid_timestamp(*at))
                throw TransportError(3, "Publish Sample: Invalid Device Timestamp");
              plugin::v1::InstanceSamplesResponse samples;
              auto *sample = samples.add_samples();
              sample->set_row(std::move(row));
              sample->set_sequence(++sequence_);
              if (at)
                *sample->mutable_at() = std::move(*at);
              write(std::move(samples));
            });
          } catch (const TransportError &error) {
            end({static_cast<grpc::StatusCode>(error.code), error.what()});
          } catch (const std::exception &error) {
            end({grpc::StatusCode::INTERNAL, error.what()});
          }
        });
      }
      read_next();
      return;
    }
    if (input.has_wind_down() && input.wind_down()) {
      state_->wind_down_requested = true;
      read_next();
      return;
    }
    if (input.has_demand()) {
      const auto &selected = input.demand().streams();
      const bool wanted = !selected.empty();
      if (stream_->producer || !selectable(selected)) {
        refuse("Select Each of This Observer's Streams at Most Once or Release Them");
        return;
      }
      if (state_->window_active) {
        if (wanted) {
          refuse("Change Sampling Demand After the Window Is Answered");
          return;
        }
        released_ = true;
      } else if (worker.joinable()) {
        worker.join();
      }
      worker = std::thread([this, wanted, answering = std::move(worker)]() mutable {
        if (answering.joinable()) {
          // Released Demand Drops the Window and Settles Its Observer Before the Stop Hook Runs.
          cancel_children(window_, "Sampling Demand Released");
          answering.join();
          state_->window_active = false;
          released_ = false;
        }
        try {
          if (sampling_ != wanted) {
            if (!wanted)
              sampling_ = false;
            Context context(state_);
            stream_->sampling->change(context, wanted);
            sampling_ = wanted;
          }
          plugin::v1::InstanceSamplesResponse response;
          response.mutable_demand();
          write(std::move(response));
          read_next();
        } catch (const std::exception &error) {
          end({grpc::StatusCode::INTERNAL, error.what()});
          closed();
        }
      });
      return;
    }
    if (input.has_child()) {
      // Retired IDs Belong Only to the Current Window's Cancelled Children.
      if (!state_->receive(input.child())) {
        refuse("Reply Only to Open Children of the Unanswered Window");
        return;
      }
      read_next();
      return;
    }
    if (!input.has_window()) {
      refuse("Send Only Window or Child Frames After Open");
      return;
    }
    const auto &grant = input.window();
    if (!stream_->observed()) {
      refuse("Send Windows Only to Interval Streams");
      return;
    }
    if (!grant.has_start() || !valid_timestamp(grant.start())) {
      refuse("Send a Window with a Valid Start Timestamp");
      return;
    }
    if (!grant.has_period() || !positive(grant.period())) {
      refuse("Send a Window with a Positive Period");
      return;
    }
    if (grant.count() == 0 || grant.sequence() > std::numeric_limits<std::uint64_t>::max() - (grant.count() - 1)) {
      refuse("Send a Window with at Least One Sample and a Representable Sequence");
      return;
    }
    bool active;
    {
      std::lock_guard lock(state_->mutex);
      active = state_->window_active;
      if (!active) {
        state_->window_active = true;
        state_->accepting_children = true;
        state_->retired.clear();
      }
    }
    if (active) {
      refuse("Await the Last Part of the Unanswered Window");
      return;
    }
    if (worker.joinable())
      worker.join();
    auto window_state = std::make_shared<Invocation>();
    window_state->transport = state_;
    window_state->request = state_->request;
    *window_state->request.mutable_capturing_executions() = grant.capturing_executions();
    window_state->requirements = state_->requirements;
    window_state->plugin = state_->plugin;
    window_ = window_state;
    const Window window{grant.start(), grant.period(), grant.count(), grant.sequence()};
    worker = std::thread([this, window_state, window] {
      try {
        answer(window_state, window);
      } catch (const TransportError &error) {
        if (released_)
          return;
        end({static_cast<grpc::StatusCode>(error.code), error.what()});
        closed();
      } catch (const std::exception &error) {
        if (released_)
          return;
        end({grpc::StatusCode::INTERNAL, error.what()});
        closed();
      }
    });
    read_next();
  }

private:
  using Response = plugin::v1::InstanceSamplesResponse;
  // Consecutive Samples of a Window: Their Columns, or the Failure That Leaves Them a Hole.
  struct Run {
    std::uint64_t offset;
    std::uint64_t count;
    Columns columns;
    std::optional<std::string> failure;
  };

  const std::vector<StreamDefinition> &streams_;
  const StreamDefinition *stream_ = nullptr;
  std::shared_ptr<Invocation> state_;
  std::size_t message_bytes_;
  std::recursive_mutex window_mutex_;
  std::uint64_t sequence_ = 0;
  bool sampling_ = false;
  std::shared_ptr<Invocation> window_;
  // Set While Released Demand Drops the Unanswered Window.
  std::atomic<bool> released_ = false;

  void answer(const std::shared_ptr<Invocation> &window_state, const Window &window) {
    // Run the Observer and Build Every Part, Then Close the Window's Children Before Any Part Is Sent.
    auto parts = stream_->collect ? collected(window_state, window) : sampled(window_state, window);
    if (released_)
      return;
    state_->accepting_children = false;
    cancel_children(window_state, "Samples Window Answered");
    for (std::size_t index = 0; index + 1 < parts.size(); ++index)
      write(std::move(parts[index]));
    // The Last Part Answers the Window; the Host May Grant the Next One Once It Arrives.
    std::lock_guard lock(window_mutex_);
    {
      std::lock_guard state_lock(state_->mutex);
      state_->window_active = false;
    }
    write(std::move(parts.back()));
  }
  std::vector<Response> sampled(const std::shared_ptr<Invocation> &window_state, const Window &window) {
    std::vector<Run> runs;
    const auto add = [&](std::uint64_t offset, std::uint64_t count, const std::optional<std::string> &failure) -> Columns & {
      if (runs.empty() || runs.back().failure.has_value() != failure.has_value())
        runs.push_back({offset, 0, Columns(stream_->row), failure});
      runs.back().count += count;
      return runs.back().columns;
    };
    std::unique_ptr<google::protobuf::Message> value;
    if (stream_->window) {
      const auto failure = attempt(window_state, window.sequence, [&](Context &context) {
        value = stream_->window(context, window);
      });
      auto &columns = add(0, window.count, failure);
      if (!failure) {
        validate_columns(stream_->row, value->GetDescriptor());
        columns.extend(*value, window.count);
      }
    } else {
      for (std::uint64_t index = 0; index < window.count; ++index) {
        const auto failure = attempt(window_state, window.sequence + index, [&](Context &context) {
          value = stream_->sample(context);
        });
        auto &columns = add(index, 1, failure);
        if (!failure)
          columns.append(*value);
      }
    }
    std::vector<Response> parts;
    const auto part = [&](std::uint64_t offset, std::uint64_t count) {
      auto *batch = parts.emplace_back().mutable_batch();
      batch->set_offset(offset);
      batch->set_count(count);
      batch->set_last(offset + count == window.count);
      return batch;
    };
    for (const auto &run : runs) {
      if (run.failure) {
        part(run.offset, run.count)->set_failure(*run.failure);
        continue;
      }
      for (const auto &[begin, end] : run.columns.parts(message_bytes_, run.offset, &run == &runs.back()))
        part(run.offset + begin, end - begin)->set_columns(run.columns.encode(begin, end));
    }
    return parts;
  }
  std::vector<Response> collected(const std::shared_ptr<Invocation> &window_state, const Window &window) {
    const auto &name = stream_->declaration.collection();
    std::vector<Response> ticks;
    for (std::uint64_t index = 0; index < window.count; ++index) {
      std::vector<CollectionRow> rows;
      const auto failure = attempt(window_state, window.sequence + index, [&](Context &context) {
        rows = stream_->collect(context);
      });
      auto &response = ticks.emplace_back();
      auto *batch = response.mutable_collection();
      batch->set_offset(index);
      batch->set_last(index + 1 == window.count);
      if (failure)
        batch->set_failure(*failure);
      std::map<std::string, plugin::v1::CollectionRows *> groups;
      for (auto &row : rows) {
        const auto member = stream_->members.find(row.stream);
        if (member == stream_->members.end() || member->second != row.type)
          throw std::invalid_argument("Observe " + name + ": Return Rows of This Collection's Streams With Their Declared Types, Not " +
                                      row.type + " for " + row.stream);
        auto *&group = groups[row.stream];
        if (!group) {
          group = batch->add_streams();
          group->set_stream(row.stream);
        }
        group->add_rows(std::move(row.bytes));
      }
      if (response.ByteSizeLong() > message_bytes_)
        throw TransportError(8, "Answer " + name + ": One Tick Needs " + std::to_string(response.ByteSizeLong()) +
                                    " Bytes but the Plugin Message Limit Is " + std::to_string(message_bytes_) +
                                    "; Return Fewer or Smaller Rows per Tick");
    }
    return ticks;
  }
  // Runs the Author's Handler Once; Its Failure Is a Hole Unless Demand Closed or Every Failure Ends Sampling.
  std::optional<std::string> attempt(const std::shared_ptr<Invocation> &window_state, std::uint64_t sequence,
                                     const std::function<void(Context &)> &handler) {
    const auto demanded = [&] {
      std::lock_guard lock(state_->mutex);
      return !released_ && !state_->closed;
    };
    if (!demanded())
      throw TransportError(1, "Sample: Demand Closed");
    Context context(window_state);
    context.sequence = sequence;
    try {
      handler(context);
      return {};
    } catch (const std::exception &error) {
      if (stream_->strict || !demanded())
        throw;
      return error.what();
    }
  }
  template <class Streams> bool selectable(const Streams &selected) const {
    std::set<std::string> streams;
    for (const auto &stream : selected)
      if (!streams.insert(stream).second || !(stream_->collect ? stream_->members.contains(stream) : stream == stream_->declaration.id()))
        return false;
    return true;
  }
  static bool valid_timestamp(const google::protobuf::Timestamp &at) {
    return at.seconds() >= -62135596800LL && at.seconds() <= 253402300799LL && at.nanos() >= 0 && at.nanos() < 1000000000;
  }
  static bool positive(const google::protobuf::Duration &period) {
    const bool valid = period.seconds() >= 0 && period.seconds() <= 315576000000LL && period.nanos() >= 0 && period.nanos() < 1000000000;
    return valid && (period.seconds() > 0 || period.nanos() > 0);
  }
  void refuse(const std::string &reason) {
    end({grpc::StatusCode::INVALID_ARGUMENT, "Sample: " + reason});
    closed();
  }
};
} // namespace harmos::plugin::detail

/* === Templates === */

/* === Public Declarations === */
