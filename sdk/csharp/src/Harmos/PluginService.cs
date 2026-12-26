// SPDX-License-Identifier: Apache-2.0

using System.Collections.Generic;
using System.Linq;
using System.Threading.Channels;
using System.Threading.Tasks;
using System.Threading;
using System;
using Google.Protobuf.WellKnownTypes;
using Google.Protobuf;
using Grpc.Core;
using Harmos.Internal.Plugin;
using Harmos;
using Microsoft.AspNetCore.Http;
using Microsoft.Extensions.Hosting;

namespace Harmos.Plugins;

internal sealed class PluginService(InstanceGetResponse description, Dictionary<string, Handler> operations,
    Dictionary<string, Publication> streams, Func<Task>[] cleanup, bool remote, IHostApplicationLifetime lifetime, Func<Exception, OperationException?>? failureMapper = null)
    : Harmos.Internal.Plugin.Instance.InstanceBase
{
  private readonly Dictionary<string, ByteString> requires = description.Declarations.Requires.ToDictionary(item => item.Id, item => item.Fingerprint);
  private readonly int limit = (int)Math.Min(description.MessageBytes, int.MaxValue);

  public override Task<InstanceGetResponse> Get(InstanceGetRequest request, ServerCallContext context)
  {
    if (request.Revision == 0)
      throw Invalid("Revision Must Be at Least One");
    return Task.FromResult(description.Clone());
  }

  public override async Task Invoke(IAsyncStreamReader<InstanceInvokeRequest> input, IServerStreamWriter<InstanceInvokeResponse> output, ServerCallContext call)
  {
    if (!await input.MoveNext(call.CancellationToken) || input.Current.FrameCase != InstanceInvokeRequest.FrameOneofCase.Request)
      throw Invalid("Request Must Be First");
    var request = input.Current.Request;
    if (request.Invocation.Length == 0 || request.Attempt == 0)
      throw Invalid("Invocation and Attempt Are Required");
    if (!operations.TryGetValue(request.Operation, out var handler))
      throw new RpcException(new global::Grpc.Core.Status(StatusCode.NotFound, "Unknown Operation"));

    IMessage decoded;
    try
    {
      decoded = handler.Decode(request.Payload);
    }
    catch (InvalidProtocolBufferException error) { throw Invalid(error.Message); }

    await call.WriteResponseHeadersAsync(new Metadata());

    using var stopped = CancellationTokenSource.CreateLinkedTokenSource(call.CancellationToken);
    var frames = Channel.CreateUnbounded<InstanceInvokeResponse>(new UnboundedChannelOptions { SingleReader = true });
    var context = new Context(request, description.Id, requires, stopped, frames.Writer);
    var processing = RunInvoke(input, handler, decoded, context, frames.Writer, call.CancellationToken);
    try
    {
      await foreach (var frame in frames.Reader.ReadAllAsync(call.CancellationToken))
        await output.WriteAsync(frame, call.CancellationToken);
    }
    finally
    {
      context.Disconnected();
      await processing;
    }
  }

  private async Task RunInvoke(IAsyncStreamReader<InstanceInvokeRequest> input, Handler handler, IMessage request,
      Context context, ChannelWriter<InstanceInvokeResponse> output, CancellationToken transport)
  {
    Task<ByteString>? executing = null;
    Task<bool>? reading = null;
    using var readingStopped = CancellationTokenSource.CreateLinkedTokenSource(transport);
    try
    {
      executing = Execute(handler, context, request);
      var inputClosed = false;
      while (!executing.IsCompleted)
      {
        if (inputClosed)
        {
          await Task.WhenAny(executing);
          break;
        }
        reading ??= input.MoveNext(readingStopped.Token);
        await Task.WhenAny(executing, reading);
        if (executing.IsCompleted)
          break;
        if (!await reading)
        {
          if (context.HasPendingCalls)
            throw new RpcException(new global::Grpc.Core.Status(StatusCode.Unavailable, "Host Closed Before Child Replies"));
          inputClosed = true;
          reading = null;
          continue;
        }
        var frame = input.Current;
        switch (frame.FrameCase)
        {
          case InstanceInvokeRequest.FrameOneofCase.Child:
            await context.Reply(frame.Child);
            break;
          case InstanceInvokeRequest.FrameOneofCase.Cancel:
            await context.Cancel(frame.Cancel.Reason);
            break;
          case InstanceInvokeRequest.FrameOneofCase.WindDown when frame.WindDown:
            context.RequestWindDown();
            break;
          default:
            throw Invalid("Expected Child Response or Cancel");
        }
        reading = null;
      }

      Response response;
      try
      {
        response = new Response { Payload = await executing };
      }
      catch (OperationException error) { response = new Response { Failure = error.Failure }; }
      catch (OperationCanceledException) when (!transport.IsCancellationRequested)
      {
        response = new Response { Failure = context.CancellationFailure().Failure };
      }
      await context.FlushCancellations();
      await output.WriteAsync(new InstanceInvokeResponse { Response = response }, transport);
      output.TryComplete();
    }
    catch (Exception error)
    {
      output.TryComplete(error);
    }
    finally
    {
      // Release the Reader Before Kestrel Can Reuse the Request Body.
      await readingStopped.CancelAsync();
      if (reading is not null)
      {
        try
        {
          await reading;
        }
        catch (OperationCanceledException) when (readingStopped.IsCancellationRequested) { }
      }
      context.Disconnected();
      if (executing is not null)
        _ = executing.ContinueWith(task => _ = task.Exception, TaskContinuationOptions.OnlyOnFaulted);
    }
  }

  private async Task<ByteString> Execute(Handler handler, Context context, IMessage request)
  {
    try
    {
      return await handler.Execute(context, request);
    }
    catch (OperationException error)
    {
      if (error.Failure.Operation.Length == 0)
        error.Failure.Operation = context.OperationId;
      if (error.Failure.Plugin.Length == 0)
        error.Failure.Plugin = context.Plugin;
      throw;
    }
    catch (OperationCanceledException) { throw; }
    catch (Exception error)
    {
      var mapped = failureMapper?.Invoke(error);
      if (mapped is not null)
      {
        if (mapped.Failure.Operation.Length == 0)
          mapped.Failure.Operation = context.OperationId;
        if (mapped.Failure.Plugin.Length == 0)
          mapped.Failure.Plugin = context.Plugin;
        throw mapped;
      }
      throw new OperationException(new Failure
      {
        Classification = Classification.Permanent,
        Code = "handler_failed",
        Message = error.Message,
        Action = "Inspect Plugin Diagnostics",
        Operation = context.OperationId,
        Plugin = context.Plugin,
        Diagnostics = error.ToString()
      });
    }
  }

  public override async Task Samples(IAsyncStreamReader<InstanceSamplesRequest> input, IServerStreamWriter<InstanceSamplesResponse> output, ServerCallContext call)
  {
    if (!await input.MoveNext(call.CancellationToken) || input.Current.FrameCase != InstanceSamplesRequest.FrameOneofCase.Open)
      throw Invalid("Open Must Be First");
    var open = input.Current.Open;
    if (!streams.TryGetValue(open.Stream, out var publication))
      throw new RpcException(new global::Grpc.Core.Status(StatusCode.NotFound, "Unknown Stream"));

    // The Host Must Receive Headers Before It Can Grant the First Window.
    await call.WriteResponseHeadersAsync(new Metadata());

    using var stopped = CancellationTokenSource.CreateLinkedTokenSource(call.CancellationToken);
    var context = new Context(new Request { Operation = open.Stream, Scope = open.Scope }, description.Id, requires, stopped);
    using var readingStopped = CancellationTokenSource.CreateLinkedTokenSource(call.CancellationToken);
    Task<bool>? reading = null;
    Task? producing = null;
    Task<IReadOnlyList<InstanceSamplesResponse>>? observing = null;
    Context? windowContext = null;
    CancellationTokenSource? windowStopped = null;
    var active = false;
    try
    {
      if (publication.Observer is not null)
      {
        ulong lastCall = 0;
        reading = input.MoveNext(readingStopped.Token);
        while (await reading)
        {
          if (input.Current.FrameCase == InstanceSamplesRequest.FrameOneofCase.Demand)
          {
            var selected = input.Current.Demand.Streams;
            if (selected.Distinct().Count() != selected.Count || !publication.Streams.IsSupersetOf(selected))
              throw Invalid("Change Sampling Demand: Select Each of This Observer's Streams at Most Once or Release Them");
            var wanted = selected.Count != 0;
            if (active != wanted)
            {
              if (!wanted)
                active = false;
              await publication.Change(context, wanted);
              active = wanted;
            }
            await output.WriteAsync(new InstanceSamplesResponse { Demand = new CollectionDemandResponse() }, call.CancellationToken);
            reading = input.MoveNext(readingStopped.Token);
            continue;
          }
          if (input.Current.FrameCase == InstanceSamplesRequest.FrameOneofCase.WindDown && input.Current.WindDown)
          {
            context.RequestWindDown();
            reading = input.MoveNext(readingStopped.Token);
            continue;
          }
          var window = Grant(input.Current);
          windowStopped = CancellationTokenSource.CreateLinkedTokenSource(stopped.Token);
          var frames = Channel.CreateUnbounded<InstanceInvokeResponse>(new UnboundedChannelOptions { SingleReader = true });
          windowContext = new Context(new Request { Operation = open.Stream, Scope = open.Scope, Attempt = 1 },
              description.Id, requires, windowStopped, frames.Writer)
          {
            Sequence = window.Sequence,
            CapturingExecutions = input.Current.Window.CapturingExecutions.ToArray(),
            At = window.Start.Clone(),
            LastCall = lastCall
          };
          if (context.WindDownRequested)
            windowContext.RequestWindDown();
          observing = publication.Observer(windowContext, window, limit);
          reading = input.MoveNext(readingStopped.Token);
          Task<bool>? available = null;
          var released = false;
          while (true)
          {
            if (reading.IsCompleted)
            {
              if (!await reading)
                return;
              if (input.Current.FrameCase == InstanceSamplesRequest.FrameOneofCase.WindDown && input.Current.WindDown)
              {
                context.RequestWindDown();
                windowContext.RequestWindDown();
                reading = input.MoveNext(readingStopped.Token);
                continue;
              }
              released = input.Current.FrameCase == InstanceSamplesRequest.FrameOneofCase.Demand && input.Current.Demand.Streams.Count == 0;
              if (released)
                break;
              if (input.Current.FrameCase != InstanceSamplesRequest.FrameOneofCase.Child)
                throw Invalid("Read Samples: Send Only Child Replies Until the Unanswered Window's Last Part");
              await windowContext.Reply(input.Current.Child);
              reading = input.MoveNext(readingStopped.Token);
            }
            while (frames.Reader.TryRead(out var frame))
              await output.WriteAsync(SampleChild(frame), call.CancellationToken);
            if (observing.IsCompleted)
              break;
            if (available is null || available.IsCompleted)
              available = frames.Reader.WaitToReadAsync(windowStopped.Token).AsTask();
            await Task.WhenAny(observing, reading, available);
          }
          if (released)
          {
            // Released Demand Drops the Window and Settles Its Observer Before the Stop Hook Runs.
            await windowContext.Cancel("Sampling Demand Released");
            await observing.ContinueWith(task => _ = task.Exception, TaskScheduler.Default);
            lastCall = windowContext.LastCall;
            (observing, windowContext) = (null, null);
            windowStopped.Dispose();
            windowStopped = null;
            continue;
          }
          var answer = await observing;
          await windowContext.Cancel("Samples Window Answered");
          await windowContext.FlushCancellations();
          while (frames.Reader.TryRead(out var frame))
            await output.WriteAsync(SampleChild(frame), call.CancellationToken);
          lastCall = windowContext.LastCall;
          foreach (var response in answer)
          {
            if (response.CalculateSize() > limit)
              throw new RpcException(new global::Grpc.Core.Status(StatusCode.Internal, $"Answer {open.Stream}: A Part Exceeds the {limit}-Byte Message Limit; Report This SDK Defect"));
            await output.WriteAsync(response, call.CancellationToken);
          }
          windowContext = null;
          windowStopped.Dispose();
          windowStopped = null;
        }
        return;
      }

      var rows = Channel.CreateBounded<Sample>(1);
      producing = Produce(publication, context, rows.Writer);
      reading = input.MoveNext(readingStopped.Token);
      var sampling = rows.Reader.WaitToReadAsync(call.CancellationToken).AsTask();
      while (true)
      {
        await Task.WhenAny(reading, sampling);
        if (reading.IsCompleted)
        {
          if (!await reading)
            break;
          if (input.Current.FrameCase == InstanceSamplesRequest.FrameOneofCase.WindDown && input.Current.WindDown)
          {
            context.RequestWindDown();
            reading = input.MoveNext(readingStopped.Token);
            continue;
          }
          throw Invalid(input.Current.FrameCase == InstanceSamplesRequest.FrameOneofCase.Window
              ? "Read Samples: Grant Windows Only to Interval Streams"
              : "Read Samples: Send No Frames After Open on Device Streams");
        }
        if (!await sampling)
        {
          await producing;
          if (await reading)
            throw Invalid("Read Samples: Send No Frames After Open on Device Streams");
          break;
        }
        while (rows.Reader.TryRead(out var sample))
        {
          sample.Sequence = ++context.Sequence;
          await output.WriteAsync(new InstanceSamplesResponse { Samples = { sample } }, call.CancellationToken);
        }
        sampling = rows.Reader.WaitToReadAsync(call.CancellationToken).AsTask();
      }
    }
    finally
    {
      // Demand Closure Must Also Join Any Outstanding Input Read.
      await readingStopped.CancelAsync();
      if (reading is not null)
      {
        try
        {
          await reading;
        }
        catch (OperationCanceledException) when (readingStopped.IsCancellationRequested) { }
      }
      context.Disconnected();
      windowContext?.Disconnected();
      if (producing is not null)
        await producing;
      if (observing is not null)
      {
        // Observe Completion After Demand Closure; Active Failures Already Propagate Above.
        try
        {
          await observing;
        }
        catch (Exception) when (stopped.IsCancellationRequested) { }
      }
      windowStopped?.Dispose();
      if (active)
        await publication.Change(context, false);
    }
  }

  private static InstanceSamplesResponse SampleChild(InstanceInvokeResponse frame) => frame.FrameCase switch
  {
    InstanceInvokeResponse.FrameOneofCase.Child => new InstanceSamplesResponse { Child = frame.Child },
    InstanceInvokeResponse.FrameOneofCase.ChildCancel => new InstanceSamplesResponse { ChildCancel = frame.ChildCancel },
    InstanceInvokeResponse.FrameOneofCase.ChildDemand => new InstanceSamplesResponse { ChildDemand = frame.ChildDemand },
    _ => throw Invalid("Write Samples: Expected Child Traffic")
  };

  private static async Task Produce(Publication publication, Context context, ChannelWriter<Sample> rows)
  {
    try
    {
      await publication.Producer!(context, rows);
      rows.TryComplete();
    }
    catch (Exception error) { rows.TryComplete(error); }
  }

  private static Window Grant(InstanceSamplesRequest frame)
  {
    if (frame.FrameCase != InstanceSamplesRequest.FrameOneofCase.Window)
      throw Invalid(frame.FrameCase == InstanceSamplesRequest.FrameOneofCase.Child
          ? "Read Samples: Send Child Replies Only While a Window Is Unanswered"
          : "Read Samples: Send Windows After Open");
    var window = frame.Window;
    if (window.Start is null)
      throw Invalid("Read Samples: Send a Window Start Timestamp");
    ValidateTimestamp(window.Start);
    var period = window.Period;
    if (period is null || period.Seconds < 0 || period.Nanos < 0 || period.Nanos >= 1_000_000_000 ||
        period.Seconds > 315_576_000_000 || (period.Seconds == 0 && period.Nanos == 0))
      throw Invalid("Read Samples: Send a Positive Window Period");
    if (window.Count == 0)
      throw Invalid("Read Samples: Send a Window Count of at Least One");
    if (window.Sequence > ulong.MaxValue - (window.Count - 1))
      throw Invalid("Read Samples: Send a Window Sequence That Numbers Every Sample Within 64 Bits");
    var start = (Int128)window.Start.Seconds * 1_000_000_000 + window.Start.Nanos;
    var end = (Int128)253_402_300_799 * 1_000_000_000 + 999_999_999;
    if (window.Count - 1 > (end - start) / ((Int128)period.Seconds * 1_000_000_000 + period.Nanos))
      throw Invalid("Read Samples: Grant a Window Whose Last Sample Fits the Timestamp Range");
    return new Window(window.Start.Clone(), period.Clone(), window.Count, window.Sequence);
  }

  internal static void ValidateTimestamp(Timestamp at)
  {
    if (at.Seconds < -62_135_596_800 || at.Seconds > 253_402_300_799 || at.Nanos < 0 || at.Nanos >= 1_000_000_000)
      throw Invalid("Invalid Timestamp: Send Seconds and Nanos Within the Protobuf Timestamp Range");
  }

  public override async Task<InstanceStopResponse> Stop(InstanceStopRequest request, ServerCallContext context)
  {
    foreach (var hook in cleanup)
      await hook();
    if (!remote)
      context.GetHttpContext().Response.OnCompleted(() =>
      {
        lifetime.StopApplication();
        return Task.CompletedTask;
      });
    return new InstanceStopResponse();
  }

  private static RpcException Invalid(string message) => new(new global::Grpc.Core.Status(StatusCode.InvalidArgument, message));
}
