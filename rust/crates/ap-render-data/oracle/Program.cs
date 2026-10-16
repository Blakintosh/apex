// The C# oracle for ap-render-data's cache pipeline: runs Apex 0.4.4's own converters (Apex.Editor's build) and writes
// what they produced, for the Rust tests to compare against byte for byte.
//
//   dotnet run -c Release --project rust/crates/ap-render-data/oracle -- crt <out.txt>
//   dotnet run -c Release --project rust/crates/ap-render-data/oracle -- convert <BO3> <out> [perKindLimit]
//
// It reads Apex.Editor/bin/Debug/net10.0 (build Apex first) and only reads the install. Its output is Activision data
// and stays out of the repository.

using System.Reflection;
using System.Runtime.CompilerServices;

var bin = Path.GetFullPath(Path.Combine(Path.GetDirectoryName(Where.SourceFile())!, "..", "..", "..", "..", "Apex.Editor", "bin", "Debug", "net10.0"));
AppDomain.CurrentDomain.AssemblyResolve += (_, e) =>
{
    var path = Path.Combine(bin, new AssemblyName(e.Name).Name + ".dll");
    return File.Exists(path) ? Assembly.LoadFrom(path) : null;
};
switch (args.ElementAtOrDefault(0))
{
    case "crt": CrtCheck.Run(args[1]); break;
    case "crt-digests": CrtDigests.Run(args[1]); break;
    case "diff": Diff.Run(args[1], args[2]); break;
    case "decode": Decode.Run(args[1], args[2], args[3]); break;
    case "wic-probe": WicProbe.Run(args[1]); break;
    case "keys": Keys.Run(); break;
    case "convert": Convert.Run(args[1], args[2], args.Length > 3 ? int.Parse(args[3]) : int.MaxValue); break;
    default: Console.Error.WriteLine("usage: crt <out.txt> | convert <BO3> <out> [perKindLimit]"); return 2;
}
return 0;

static class Where
{
    public static string SourceFile([CallerFilePath] string path = "") => path;
}
