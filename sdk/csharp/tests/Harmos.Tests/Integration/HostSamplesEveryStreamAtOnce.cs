// SPDX-License-Identifier: Apache-2.0

using System.Collections.Generic;
using System.Linq;
using System.Net.Http;
using System.Threading.Tasks;
using System.Threading;
using System;
using Google.Protobuf.WellKnownTypes;
using Grpc.Core;
using Grpc.Net.Client;
using Harmos.Internal.Plugin;
using Xunit;

namespace Harmos.Tests.Integration;

public sealed class HostSamplesEveryStreamAtOnce
{
  private const int Streams = 130;

  [Fact]
  public async Task OneConnectionSamplesMoreStreamsThanKestrelAllowsByDefault()
  {
    // Serve a Plugin With More Streams Than One Connection Carries by Default.
    var names = Enumerable.Range(0, Streams).Select(index => $"many.channel_{index:000}").ToArray();
    var plugin = new Harmos.Plugins.Plugin("many", "1.0.0").Register(ctx =>
    {
      foreach (var name in names)
        ctx.Register(name, new Duration { Seconds = 1 }, context => Task.FromResult(new StringValue { Value = name }));
    });
    // Guards Against a Hang: the Host Would Wait Forever for the First Stream Beyond the Limit.
    using var guard = new CancellationTokenSource(TimeSpan.FromMinutes(2));
    await using var listener = await plugin.StartAsync("127.0.0.1:0", cancellationToken: guard.Token);
    // The Host Keeps One Connection per Plugin; This Client Would Otherwise Open a Second One at the Limit.
    using var connection = new SocketsHttpHandler { EnableMultipleHttp2Connections = false };
    using var channel = GrpcChannel.ForAddress($"http://{listener.Address}", new GrpcChannelOptions { HttpHandler = connection });
    var client = new Instance.InstanceClient(channel);

    // Hold Every Stream's Sampling Open at Once, as a Host Does While It Captures Them All.
    var calls = new List<AsyncDuplexStreamingCall<InstanceSamplesRequest, InstanceSamplesResponse>>();
    try
    {
      foreach (var name in names)
      {
        var call = client.Samples(cancellationToken: guard.Token);
        calls.Add(call);
        await call.RequestStream.WriteAsync(new InstanceSamplesRequest { Open = new SamplesSelection { Stream = name } }, guard.Token);
        await call.RequestStream.WriteAsync(new InstanceSamplesRequest { Demand = new CollectionDemand { Streams = { name } } }, guard.Token);
        Assert.True(await call.ResponseStream.MoveNext(guard.Token));
        Assert.NotNull(call.ResponseStream.Current.Demand);
      }
      Assert.Equal(Streams, calls.Count);
    }
    finally
    {
      foreach (var call in calls)
        call.Dispose();
    }
  }
}
