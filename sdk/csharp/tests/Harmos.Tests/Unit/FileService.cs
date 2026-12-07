// SPDX-License-Identifier: Apache-2.0

using System.IO;
using System.Linq;
using Harmos.Internal.Plugin;
using Harmos.Plugins;
using Harmos;
using Xunit;

namespace Harmos.Tests.Unit;

public sealed class FileService
{
  [Fact]
  public void EveryPluginServesItsFilesToItsHostOnly()
  {
    // Lay Out the Plugin's Files
    var root = Directory.CreateTempSubdirectory().FullName;
    Directory.CreateDirectory(Path.Combine(root, "data", "deeper"));
    foreach (var path in new[] { "a.json", "Data.json", "data/sample.bin", "data/deeper/sample.txt", "data/deeper/b.json" })
      System.IO.File.WriteAllText(Path.Combine(root, path), path);

    // The Service Follows the Plugin's Own Operations as Protected Declarations
    var declarations = new Harmos.Plugins.Plugin("reader", "1.0.0").Declarations();
    Assert.Equal(new[] { "reader.files.list", "reader.files.read" }, declarations.Operations.Select(operation => operation.Id));
    Assert.All(declarations.Operations, operation => Assert.Equal(Visibility.Protected, operation.Visibility));

    // Globs Match Slash-Relative Paths Case-Sensitively, as globset Does
    string[] Paths(params string[] globs)
    {
      var request = new FilesListRequest { Root = root };
      request.Include.AddRange(globs);
      return Files.Select(request).Files.Select(file => file.Path).ToArray();
    }
    Assert.Equal(new[] { "Data.json", "a.json" }, Paths("*.json"));
    Assert.Equal(new[] { "Data.json", "a.json", "data/deeper/b.json" }, Paths("**/*.json"));
    Assert.Equal(new[] { "data/deeper/sample.txt", "data/sample.bin" }, Paths("data/**/sample.*"));
    Assert.Equal(new[] { "data/deeper/sample.txt", "data/sample.bin" }, Paths("data/**/*.{bin,txt}"));
    Assert.Empty(Paths("data.json", "**/a.json/extra"));

    // Without Globs the Root Is One File; a Range Stops at the End of the File
    var file = Assert.Single(Files.Select(new FilesListRequest { Root = Path.Combine(root, "a.json") }).Files);
    Assert.Equal(("", 6ul), (file.Path, file.Size));
    var read = Files.Read(new FilesReadRequest { Path = Path.Combine(root, "a.json"), Offset = 2, Length = 10 });
    Assert.Equal("json", read.Data.ToStringUtf8());
    Assert.Throws<System.ArgumentException>(() => new Harmos.Plugins.Plugin("reader", "1.0.0")
        .Register(ctx => ctx.Register(new Operation<FilesReadRequest, FilesReadResponse>("reader.files.read", Visibility.Protected),
            (_, _) => System.Threading.Tasks.Task.FromResult(new FilesReadResponse()))).Declarations());
  }
}
