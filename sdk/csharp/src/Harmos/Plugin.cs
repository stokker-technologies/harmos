// SPDX-License-Identifier: Apache-2.0

using System.Collections.Generic;
using System.Linq;
using System.Net;
using System.Security.Cryptography;
using System.Threading.Channels;
using System.Threading.Tasks;
using System.Threading;
using System;
using Google.Protobuf.Reflection;
using Google.Protobuf.WellKnownTypes;
using Google.Protobuf;
using Grpc.Core;
using Grpc.Net.Client;
using Harmos.Internal.Plugin;
using Harmos;
using Microsoft.AspNetCore.Builder;
using Microsoft.AspNetCore.Hosting;
using Microsoft.AspNetCore.Server.Kestrel.Core;
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Hosting;
using Microsoft.Extensions.Logging;

namespace Harmos.Plugins;

public delegate void Registration(Registrar ctx);

public readonly record struct Descriptor<T>();

/// <summary>Accumulate declarations without acquiring runtime resources.</summary>
public sealed class Registrar
{
  internal readonly Declarations declarations = new() { Types_ = new() };
  internal readonly Dictionary<string, Handler> operations = [];
  internal readonly Dictionary<string, Publication> streams = [];

  public Registrar Register(Registration catalog)
  {
    catalog(this);
    return this;
  }

  public Registrar Register<TRequest, TResponse>(Operation<TRequest, TResponse> operation, Func<Context, TRequest, Task<TResponse>> handler)
      where TRequest : IMessage<TRequest>, new()
      where TResponse : IMessage<TResponse>, new()
  {
    var contract = operation.Contract.Clone();
    if (operation.IsWatch)
      throw new ArgumentException($"Register {contract.Id}: Plugin Operations Are Unary");
    if (contract.Visibility is not (Visibility.Private or Visibility.Protected or Visibility.Public))
      throw new ArgumentException($"Register {contract.Id}: Explicit Visibility Is Required");
    if (!operations.TryAdd(contract.Id, new Handler(
        payload => operation.Decode(payload),
        async (context, request) => (await handler(context, (TRequest)request)).ToByteString(), contract)))
      throw new ArgumentException($"Duplicate Operation: {contract.Id}");
    declarations.Operations.Add(contract);
    Descriptors.Merge(declarations.Types_, operation.Types);
    return this;
  }

  /// <summary>Register a payload descriptor independently of executable declarations.</summary>
  public Registrar Register<T>(Descriptor<T> descriptor) where T : IMessage<T>, new()
  {
    Descriptors.Merge(declarations.Types_, Descriptors.Types(new T().Descriptor));
    return this;
  }

  public Registrar Register<TRequest, TResponse>(Operation<TRequest, TResponse> operation)
      where TRequest : IMessage<TRequest>, new()
      where TResponse : IMessage<TResponse>, new()
  {
    if (declarations.Requires.Any(item => item.Id == operation.Contract.Id))
      throw new ArgumentException($"Duplicate Requirement: {operation.Contract.Id}");
    declarations.Requires.Add(new Requirement { Id = operation.Contract.Id, Fingerprint = operation.Contract.Fingerprint });
    Descriptors.Merge(declarations.Types_, operation.Types);
    return this;
  }

  /// <summary>Declare an interval stream answered one sample at a time, in order, for every sample of each host window.</summary>
  /// <remarks>A failed sample leaves a hole and sampling continues; <paramref name="strict"/> ends sampling at the first failure.</remarks>
  public Registrar Register<TRow>(string stream, Duration? interval, Func<Context, Task<TRow>> observer,
      string description = "", string intervalSetting = "", string windowSetting = "",
      Func<Context, Task>? onStart = null, Func<Context, Task>? onStop = null, bool strict = false) where TRow : IMessage<TRow>, new()
  {
    var row = new TRow().Descriptor;
    var fields = Columns.RowFields(row, stream);
    return AddInterval([new CollectionStream(stream, row, description)], "", interval, intervalSetting, windowSetting, async (context, window, limit) =>
    {
      var count = Columns.Capacity(window, stream);
      var runs = new List<Run>();
      var rows = new List<IMessage>();
      void Sampled(int end)
      {
        if (rows.Count != 0)
          runs.Add(new Run(end - rows.Count, rows.Count, Columns.FromRows(row, fields, rows)));
        rows = [];
      }
      for (var index = 0; index < count; index++)
      {
        var (value, failure) = await Sample(window.Context(context, index), observer, strict);
        if (failure is null)
          rows.Add(value ?? throw Columns.Failed($"Observe {stream}: Return a Row for Every Sample"));
        else if (rows.Count == 0 && runs.Count != 0)
          runs[^1] = runs[^1] with
          {
            Count = runs[^1].Count + 1
          };
        else
        {
          Sampled(index);
          runs.Add(new Run(index, 1, null, failure));
        }
      }
      Sampled(count);
      return Run.Answer(runs, limit, stream);
    }, onStart, onStop);
  }

  /// <summary>Declare an interval stream whose observer answers each host window with its columns message.</summary>
  /// <remarks>TColumns repeats every TRow field with the same number and type and holds one value per sample. A failed window leaves
  /// a hole and sampling continues; <paramref name="strict"/> ends sampling at the first failure.</remarks>
  public Registrar Register<TRow, TColumns>(string stream, Duration? interval, Func<Context, Window, Task<TColumns>> observer,
      string description = "", string intervalSetting = "", string windowSetting = "",
      Func<Context, Task>? onStart = null, Func<Context, Task>? onStop = null, bool strict = false)
      where TRow : IMessage<TRow>, new()
      where TColumns : IMessage<TColumns>, new()
  {
    var row = new TRow().Descriptor;
    var fields = Columns.Mirror(row, new TColumns().Descriptor, stream);
    return AddWindow(new CollectionStream(stream, row, description), interval, observer, intervalSetting, windowSetting, onStart, onStop, strict,
        (columns, window) => Columns.FromColumns(row, fields, columns, window, stream));
  }

  /// <summary>Declare an interval stream whose observer answers each host window with one row per sample, in order.</summary>
  /// <remarks>Columns avoid one message per sample at high rates. A failed window leaves a hole and sampling continues;
  /// <paramref name="strict"/> ends sampling at the first failure.</remarks>
  public Registrar Register<TRow>(string stream, Duration? interval, Func<Context, Window, Task<IReadOnlyList<TRow>>> observer,
      string description = "", string intervalSetting = "", string windowSetting = "",
      Func<Context, Task>? onStart = null, Func<Context, Task>? onStop = null, bool strict = false) where TRow : class, IMessage<TRow>, new()
  {
    var row = new TRow().Descriptor;
    var fields = Columns.RowFields(row, stream);
    return AddWindow(new CollectionStream(stream, row, description), interval, observer, intervalSetting, windowSetting, onStart, onStop, strict,
        (rows, window) => (ulong)rows.Count == window.Count && !rows.Contains(null)
            ? Columns.FromRows(row, fields, rows)
            : throw Columns.Failed($"Observe {stream}: Return {window.Count} Rows, One per Sample, Not {rows.Count}"));
  }

  /// <summary>Declare one observer that fills several streams: each tick returns any number of rows for any of them.</summary>
  /// <remarks>A failed tick leaves a hole in every stream and sampling continues; <paramref name="strict"/> ends sampling at the
  /// first failure.</remarks>
  public Registrar Register(IReadOnlyList<CollectionStream> streams, Duration? interval,
      Func<Context, Task<IReadOnlyList<(string Stream, IMessage Row)>>> observer, string intervalSetting = "", string windowSetting = "",
      Func<Context, Task>? onStart = null, Func<Context, Task>? onStop = null, bool strict = false)
  {
    if (streams.Count == 0)
      throw new ArgumentException("Declare Collection: List at Least One Stream", nameof(streams));
    var name = streams.Select(stream => stream.Id).Min(StringComparer.Ordinal)!;
    var types = streams.DistinctBy(stream => stream.Id).ToDictionary(stream => stream.Id, stream => stream.Row.FullName);
    return AddInterval(streams, name, interval, intervalSetting, windowSetting, async (context, window, limit) =>
    {
      var ticks = new InstanceSamplesResponse[Columns.Capacity(window, name)];
      for (var index = 0; index < ticks.Length; index++)
      {
        var batch = new CollectionBatch { Offset = (ulong)index, Last = index == ticks.Length - 1 };
        var (rows, failure) = await Sample(window.Context(context, index), observer, strict);
        if (failure is not null)
          batch.Failure = failure;
        else
          foreach (var group in (rows ?? throw Columns.Failed($"Observe {name}: Return a List of Rows for Every Tick")).GroupBy(row => row.Stream))
          {
            if (!types.TryGetValue(group.Key, out var type) || group.Any(row => row.Row?.Descriptor.FullName != type))
              throw Columns.Failed($"Observe {name}: Return Rows of This Collection's Streams With Their Declared Types, Not {group.Key}");
            batch.Streams.Add(new CollectionRows { Stream = group.Key, Rows = { group.Select(row => row.Row.ToByteString()) } });
          }
        ticks[index] = new InstanceSamplesResponse { Collection = batch };
        if (ticks[index].CalculateSize() is var size && size > limit)
          throw new RpcException(new global::Grpc.Core.Status(StatusCode.ResourceExhausted,
              $"Answer {name}: One Tick Needs {size} Bytes but the Plugin Message Limit Is {limit}; Return Fewer or Smaller Rows per Tick"));
      }
      return ticks;
    }, onStart, onStop);
  }

  public Registrar Register<TRow>(string stream, Func<Context, Publisher<TRow>, Task> producer, string description = "")
      where TRow : IMessage<TRow>, new()
  {
    return AddStream(new StreamDeclaration { Id = stream, Description = description }, new TRow().Descriptor,
        new Publication(new HashSet<string> { stream }, null, (context, rows) => producer(context, new Publisher<TRow>(rows, context.CancellationToken))));
  }

  public Registrar Register<T>(T value) where T : IMessage<T>
  {
    var name = value.Descriptor.FullName;
    if (declarations.Sections.Any(item => item.Type == name))
      throw new ArgumentException($"Duplicate Section: {name}");
    declarations.Sections.Add(new Section { Type = name, Payload = value.ToByteString() });
    Descriptors.Merge(declarations.Types_, Descriptors.Types(value.Descriptor));
    return this;
  }

  /// <summary>Declare a library-stored setting with an explicit typed default.</summary>
  public Registrar Register(string name, SettingValue defaultValue, string title = "", string description = "",
      SettingValue? minimum = null, SettingValue? maximum = null, IEnumerable<SettingValue>? choices = null, bool required = false)
  {
    var section = declarations.Sections.SingleOrDefault(item => item.Type == SettingsDeclarations.Descriptor.FullName);
    var settings = section is null ? new SettingsDeclarations() : SettingsDeclarations.Parser.ParseFrom(section.Payload);
    var declaration = new SettingDeclaration
    {
      Name = name,
      Title = title,
      Description = description,
      Default = defaultValue.Clone(),
      Minimum = minimum?.Clone(),
      Maximum = maximum?.Clone(),
      Required = required
    };
    if (choices is not null)
      declaration.Choices.AddRange(choices.Select(value => value.Clone()));
    settings.Values.Add(declaration);
    if (section is null)
      return Register(settings);
    section.Payload = settings.ToByteString();
    return this;
  }

  /// <summary>Run the author's handler once; its failure is a hole unless demand closed or every failure ends sampling.</summary>
  private static async Task<(TValue? Value, string? Failure)> Sample<TValue>(Context context, Func<Context, Task<TValue>> observer, bool strict)
  {
    // Demand Closure Stops the Window Before Its Remaining Samples.
    context.CancellationToken.ThrowIfCancellationRequested();
    try
    {
      return (await observer(context), null);
    }
    catch (Exception error) when (!strict && !context.Closed) { return (default, error.Message); }
  }

  private Registrar AddWindow<TAnswer>(CollectionStream stream, Duration? interval, Func<Context, Window, Task<TAnswer>> observer,
      string intervalSetting, string windowSetting, Func<Context, Task>? onStart, Func<Context, Task>? onStop, bool strict,
      Func<TAnswer, Window, Columns> read) =>
      AddInterval([stream], "", interval, intervalSetting, windowSetting, async (context, window, limit) =>
      {
        var count = Columns.Capacity(window, stream.Id);
        var (answer, failure) = await Sample(context, context => observer(context, window), strict);
        var columns = failure is null ? read(answer ?? throw Columns.Failed($"Observe {stream.Id}: Return the Window's Samples"), window) : null;
        return Run.Answer([new Run(0, count, columns, failure ?? "")], limit, stream.Id);
      }, onStart, onStop);

  private Registrar AddInterval(IReadOnlyList<CollectionStream> members, string collection, Duration? interval, string intervalSetting,
      string windowSetting, Func<Context, Window, int, Task<IReadOnlyList<InstanceSamplesResponse>>> observer, Func<Context, Task>? onStart, Func<Context, Task>? onStop)
  {
    var publication = new Publication(members.Select(member => member.Id).ToHashSet(), observer, null, onStart, onStop);
    foreach (var member in members)
    {
      if (interval is null && string.IsNullOrEmpty(intervalSetting))
        throw new ArgumentException($"Declare {member.Id}: Give an Interval or Interval Setting");
      if (interval is not null && (interval.Seconds < 0 || interval.Nanos < 0 || interval.Nanos >= 1_000_000_000 ||
          interval.Seconds > 315_576_000_000 || (interval.Seconds == 0 && interval.Nanos == 0)))
        throw new ArgumentException($"Declare {member.Id}: Give a Positive Protobuf Duration Interval", nameof(interval));
      AddStream(new StreamDeclaration
      {
        Id = member.Id,
        Interval = interval?.Clone(),
        Description = member.Description,
        IntervalSetting = intervalSetting,
        WindowSetting = windowSetting,
        Collection = collection
      }, member.Row, publication);
    }
    return this;
  }

  private Registrar AddStream(StreamDeclaration declaration, MessageDescriptor row, Publication publication)
  {
    ArgumentException.ThrowIfNullOrWhiteSpace(declaration.Id);
    if (!streams.TryAdd(declaration.Id, publication))
      throw new ArgumentException($"Duplicate Stream: {declaration.Id}");
    declaration.Row = row.FullName;
    declarations.Streams.Add(declaration);
    Descriptors.Merge(declarations.Types_, Descriptors.Types(row));
    return this;
  }
}

/// <summary>A plugin assembled from typed async methods, including instance methods with shared state.</summary>
public sealed class Plugin(string id, string version, StorageTransferSettings? transfer = null)
{
  private readonly StorageTransferSettings transferSettings = transfer?.Clone() ?? new();
  private static readonly Timestamp StartedAt = Timestamp.FromDateTime(DateTime.UtcNow);
  private readonly Registrar registrar = new();
  private Func<Exception, OperationException?>? failureMapper;

  public Plugin FailureMapper(Func<Exception, OperationException?> mapper)
  {
    failureMapper = mapper;
    return this;
  }
  private readonly List<Func<Task>> cleanup = [];

  public Plugin Register(Registration catalog)
  {
    registrar.Register(catalog);
    return this;
  }

  public Plugin Lane(Lane lane)
  {
    var declaration = lane.Declaration;
    if (registrar.declarations.Lanes.Any(item => item.Name == declaration.Name))
      throw new ArgumentException($"Declare Lane `{declaration.Name}`: Declare Each Name Once");
    registrar.declarations.Lanes.Add(declaration.Clone());
    return this;
  }

  public Plugin OnStop(Func<Task> hook)
  {
    cleanup.Add(hook);
    return this;
  }

  public Declarations Declarations()
  {
    ArgumentException.ThrowIfNullOrWhiteSpace(id);
    ArgumentException.ThrowIfNullOrWhiteSpace(version);
    foreach (var operation in registrar.operations.Values)
    {
      var contract = operation.Contract;
      if (contract.Lane.Length == 0)
        continue;
      if (contract.Id == $"{id}.initialize" || contract.Id == $"{id}.finalize")
        throw new ArgumentException($"Declare Operation `{contract.Id}` Lane `{contract.Lane}`: Remove the Lifecycle Lane Assignment");
      if (!registrar.declarations.Lanes.Any(lane => lane.Name == contract.Lane))
        throw new ArgumentException($"Declare Operation `{contract.Id}` Lane `{contract.Lane}`: Declare This Lane in the Plugin");
    }
    var result = registrar.declarations.Clone();
    foreach (var (handler, types) in Files.Serve(id))
    {
      if (registrar.operations.ContainsKey(handler.Contract.Id))
        throw new ArgumentException($"Register {handler.Contract.Id}: The Built-In File Service Reserves This Name; Choose Another");
      result.Operations.Add(handler.Contract);
      Descriptors.Merge(result.Types_, types);
    }
    result.Digest = ByteString.CopyFrom(SHA256.HashData(result.ToByteArray()));
    return result;
  }

  /// <summary>Bind an addressable listener. Port zero selects a free port; remote mode remains alive after Stop.</summary>
  public async Task<Listener> StartAsync(string address, bool remote = true, CancellationToken cancellationToken = default)
  {
    var snapshot = Declarations();
    var endpoint = IPEndPoint.Parse(address);
    if (!remote && !IPAddress.IsLoopback(endpoint.Address))
      throw new ArgumentException("Managed Address Must Be Loopback");

    var builder = WebApplication.CreateSlimBuilder();
    builder.Logging.ClearProviders();
    builder.WebHost.ConfigureKestrel(options =>
    {
      // A Host Holds One Call per Observed Stream on One Connection, and Kestrel Accepts Only 100 of Them by Default.
      options.Limits.Http2.MaxStreamsPerConnection = int.MaxValue;
      options.Listen(endpoint.Address, endpoint.Port, listener => listener.Protocols = HttpProtocols.Http2);
    });
    var maximum = Transfer.MessageBytes(transferSettings);
    builder.Services.AddGrpc(options => { options.MaxReceiveMessageSize = maximum; options.MaxSendMessageSize = maximum; });
    builder.Services.AddSingleton(provider => Service(snapshot, (ulong)maximum, remote, provider.GetRequiredService<IHostApplicationLifetime>()));

    var app = builder.Build();
    try
    {
      app.MapGrpcService<PluginService>();
      await app.StartAsync(cancellationToken);
      var bound = new Uri(app.Urls.Single());
      return new Listener(app, bound.Authority);
    }
    catch
    {
      await app.DisposeAsync();
      throw;
    }
  }

  /// <summary>Serve plain gRPC until Stop; with launch credentials, announce the bound address to the host once.</summary>
  public async Task RunAsync(string address = "127.0.0.1:0", bool remote = false, CancellationToken cancellationToken = default)
  {
    var endpoint = Environment.GetEnvironmentVariable("HARMOS_HOST_ENDPOINT");
    var token = Environment.GetEnvironmentVariable("HARMOS_LAUNCH_TOKEN");
    if (endpoint is not null && token is null)
      throw new InvalidOperationException("Start Plugin: Set HARMOS_LAUNCH_TOKEN Beside HARMOS_HOST_ENDPOINT");
    if (endpoint is null && token is not null)
      throw new InvalidOperationException("Start Plugin: Set HARMOS_HOST_ENDPOINT Beside HARMOS_LAUNCH_TOKEN");
    await using var listener = await StartAsync(address, remote, cancellationToken);
    if (endpoint is not null && token is not null)
    {
      using var channel = GrpcChannel.ForAddress($"http://{endpoint}");
      try
      {
        await new Launches.LaunchesClient(channel).AnnounceAsync(new LaunchesAnnounceRequest { Token = token, Address = listener.Address },
            cancellationToken: cancellationToken);
      }
      catch (RpcException error)
      {
        throw new InvalidOperationException($"Announce Plugin Launch: {error.Status.Detail}", error);
      }
    }
    await listener.WaitAsync(cancellationToken);
  }

  /// <summary>The served instance; message_bytes bounds every response, including each window part.</summary>
  internal PluginService Service(Declarations snapshot, ulong messageBytes, bool remote, IHostApplicationLifetime lifetime) => new(new InstanceGetResponse
  {
    Id = id,
    Version = version,
    StartedAt = StartedAt.Clone(),
    Declarations = snapshot,
    Revision = 1,
    Sdk = "harmos_csharp",
    SdkVersion = "0.1.0",
    MessageBytes = messageBytes
  }, new(registrar.operations.Concat(Files.Serve(id).Select(served => KeyValuePair.Create(served.Handler.Contract.Id, served.Handler)))),
      new(registrar.streams), cleanup.ToArray(), remote, lifetime, failureMapper);


}

/// <summary>Own a bound plugin transport; dispose it to stop serving and release its resources.</summary>
public sealed class Listener : IAsyncDisposable
{
  private readonly WebApplication app;

  internal Listener(WebApplication app, string address)
  {
    this.app = app;
    Address = address;
  }

  public string Address
  {
    get;
  }

  public Task WaitAsync(CancellationToken cancellationToken = default) => app.WaitForShutdownAsync(cancellationToken);

  public async ValueTask DisposeAsync()
  {
    try
    {
      // A Canceled Token Ends Every Accepted Call at Once Instead of Waiting for Its Host to End It.
      await app.StopAsync(new CancellationToken(canceled: true));
    }
    finally
    {
      await app.DisposeAsync();
    }
  }
}

internal sealed record Handler(Func<ByteString, IMessage> Decode, Func<Context, IMessage, Task<ByteString>> Execute, OperationContract Contract);

internal sealed record Publication(IReadOnlySet<string> Streams, Func<Context, Window, int, Task<IReadOnlyList<InstanceSamplesResponse>>>? Observer,
    Func<Context, ChannelWriter<Sample>, Task>? Producer,
    Func<Context, Task>? OnStart = null, Func<Context, Task>? OnStop = null)
{
  private readonly SemaphoreSlim gate = new(1);
  private int active;

  internal async Task Change(Context context, bool start)
  {
    await gate.WaitAsync();
    try
    {
      if (start)
      {
        if (active == 0 && OnStart is not null)
          await OnStart(context);
        active++;
        return;
      }
      active--;
      if (active == 0 && OnStop is not null)
        await OnStop(context);
    }
    finally
    {
      gate.Release();
    }
  }
}
