// SPDX-License-Identifier: Apache-2.0

using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading.Tasks;
using System;
using Google.Protobuf.Reflection;
using Google.Protobuf.WellKnownTypes;
using Google.Protobuf;
using Harmos.Internal.Plugin;
using Harmos;

namespace Harmos.Plugins;

/// <summary>The built-in file service every plugin serves to its host as protected operations, after its own.</summary>
internal static class Files
{
  internal static IEnumerable<(Handler Handler, FileDescriptorSet Types)> Serve(string plugin)
  {
    var list = new Operation<FilesListRequest, FilesListResponse>($"{plugin}.files.list", Visibility.Protected);
    var read = new Operation<FilesReadRequest, FilesReadResponse>($"{plugin}.files.read", Visibility.Protected);
    yield return (new Handler(payload => list.Decode(payload),
        async (_, request) => (await Task.Run(() => Select((FilesListRequest)request))).ToByteString(), list.Contract), list.Types);
    yield return (new Handler(payload => read.Decode(payload),
        async (_, request) => (await Task.Run(() => Read((FilesReadRequest)request))).ToByteString(), read.Contract), read.Types);
  }

  /// <summary>Globs match slash-relative paths as globset does; links are never followed and a missing root selects nothing.</summary>
  internal static FilesListResponse Select(FilesListRequest request)
  {
    var response = new FilesListResponse();
    if (request.Include.Count == 0)
    {
      if (Row(request.Root, "") is { } file)
        response.Files.Add(file);
      return response;
    }
    var patterns = request.Include.Select(Pattern).ToArray();
    var recursive = request.Include.Any(glob => glob.Contains('/') || glob.Contains("**"));
    var files = new List<SourceFile>();
    var directories = new Stack<string>([""]);
    while (directories.TryPop(out var directory))
    {
      var folder = new DirectoryInfo(Path.Combine(request.Root, directory));
      if (!folder.Exists)
        continue;
      foreach (var entry in folder.EnumerateFileSystemInfos())
      {
        if (entry.Attributes.HasFlag(System.IO.FileAttributes.ReparsePoint))
          continue;
        var path = directory.Length == 0 ? entry.Name : $"{directory}/{entry.Name}";
        if (entry is DirectoryInfo)
        {
          if (recursive)
            directories.Push(path);
        }
        else if (patterns.Any(pattern => pattern.IsMatch(path)) && Row(entry.FullName, path) is { } file)
          files.Add(file);
      }
    }
    response.Files.AddRange(files.OrderBy(file => file.Path, StringComparer.Ordinal));
    return response;
  }

  /// <summary>Up to the requested length from the offset; fewer at the end of the file.</summary>
  internal static FilesReadResponse Read(FilesReadRequest request)
  {
    using var stream = new FileStream(request.Path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
    var available = Math.Max(0, stream.Length - (long)Math.Min(request.Offset, (ulong)stream.Length));
    var data = new byte[Math.Min((long)Math.Min(request.Length, int.MaxValue), available)];
    stream.Seek((long)request.Offset, SeekOrigin.Begin);
    stream.ReadExactly(data);
    return new FilesReadResponse { Data = ByteString.CopyFrom(data) };
  }

  // The Platform Exposes No Portable File Identity, So the Host Fingerprints Content Instead.
  private static SourceFile? Row(string path, string relative)
  {
    var info = new FileInfo(path);
    if (!info.Exists || info.Attributes.HasFlag(System.IO.FileAttributes.ReparsePoint))
      return null;
    return new SourceFile { Path = relative, Size = (ulong)info.Length, Modified = Timestamp.FromDateTime(info.LastWriteTimeUtc) };
  }

  /// <summary>`*` and `?` stay within a segment, `**` crosses segments when it is one, `{a,b}` alternates.</summary>
  internal static Regex Pattern(string glob)
  {
    var pattern = new StringBuilder("^");
    var alternatives = 0;
    for (var index = 0; index < glob.Length; index++)
    {
      var character = glob[index];
      var segment = index == 0 || glob[index - 1] == '/';
      if (character == '*' && index + 1 < glob.Length && glob[index + 1] == '*')
      {
        var end = index + 2 == glob.Length;
        if (segment && end)
          pattern.Append(".*");
        else if (segment && glob[index + 2] == '/')
        {
          pattern.Append("(?:.*/)?");
          index++;
        }
        else
          pattern.Append("[^/]*");
        index++;
        continue;
      }
      if (character == '{' || (alternatives > 0 && character is '}' or ','))
      {
        alternatives += character == '{' ? 1 : character == '}' ? -1 : 0;
        pattern.Append(character == '{' ? "(?:" : character == '}' ? ")" : "|");
        continue;
      }
      var closing = glob.IndexOf(']', index + 1);
      pattern.Append(character switch
      {
        '*' => "[^/]*",
        '?' => "[^/]",
        '[' when closing > index => Class(glob[(index + 1)..closing]),
        _ => Regex.Escape(character.ToString())
      });
      if (character == '[' && closing > index)
        index = closing;
    }
    return new Regex(pattern.Append('$').ToString(), RegexOptions.CultureInvariant);
  }

  private static string Class(string members) =>
      "[" + (members.StartsWith('!') || members.StartsWith('^') ? "^" + members[1..] : members).Replace("\\", "\\\\") + "]";
}
