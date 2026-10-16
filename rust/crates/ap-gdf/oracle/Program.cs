// The C# oracle for ap-gdf: runs Apex's own deffile code (Apex.Editor's build) over a deffiles folder and writes what
// it produced, in the formats ap-gdf's tests compare against (tests/common/mod.rs).
//
//   dotnet run --project rust/crates/ap-gdf/oracle -- <deffiles> <out>            schemas, .overlays, .buttons, .defaults
//   dotnet run --project rust/crates/ap-gdf/oracle -- <deffiles> <out> techsets   .library, .material, .materialoverlays
//
// It reads Apex.Editor/bin/Debug/net10.0 (build Apex first) and only reads <deffiles>; the second form needs the
// install's share/raw/techsetdefs_stable_toolsgfx beside it. The goldens in tests/golden are its output over
// tests/fixtures; dumps of a real install hold Activision's text and stay out of the repository.

using System.Globalization;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Text;

var bin = Path.GetFullPath(Path.Combine(Path.GetDirectoryName(Oracle.SourceFile())!, "..", "..", "..", "..", "Apex.Editor", "bin", "Debug", "net10.0"));
AppDomain.CurrentDomain.AssemblyResolve += (_, e) =>
{
    var path = Path.Combine(bin, new AssemblyName(e.Name).Name + ".dll");
    return File.Exists(path) ? Assembly.LoadFrom(path) : null;
};
if (args.Length > 2) Oracle.RunTechsets(args[0], args[1]); else Oracle.Run(args[0], args[1]);

static class Oracle
{
    public static string SourceFile([CallerFilePath] string path = "") => path;

    static string Esc(string? s) => s is null ? "\u2400" : s.Replace("\\", "\\\\").Replace("\t", "\\t").Replace("\n", "\\n").Replace("\r", "\\r");
    static string D(double d) => d.ToString("R", CultureInfo.InvariantCulture);

    [MethodImpl(MethodImplOptions.NoInlining)]
    public static void Run(string deffiles, string output)
    {
        var warnings = new List<string>();
        var schemas = Apex.Editor.Services.Gdf.GdfSchemaLoader.LoadAll(deffiles, w => { lock (warnings) warnings.Add(w); });
        var asm = typeof(Apex.Editor.Services.Gdf.GdfSchemaLoader).Assembly;
        var programs = (System.Collections.IDictionary)asm.GetType("Apex.Editor.Services.Gdf.GdfRuntime")!
            .GetField("Programs", BindingFlags.NonPublic | BindingFlags.Static)!.GetValue(null)!;
        var interp = asm.GetType("Apex.Editor.Services.Gdf.GdfInterpreter")!;
        var run = interp.GetMethods(BindingFlags.Public | BindingFlags.Static).First(m => m.Name == "Run" && m.GetParameters().Length == 3);
        var sb = new StringBuilder();
        foreach (var name in schemas.Keys.OrderBy(k => k, StringComparer.OrdinalIgnoreCase))
        {
            var s = schemas[name];
            var host = run.Invoke(null, new[] { programs[name], "GenerateUI", null });
            var entries = (System.Collections.ICollection)host!.GetType().GetField("Entries")!.GetValue(host)!;
            sb.Append($"#{name}\t{entries.Count}\t{s.Properties.Count}\t{s.GdfName}\n");
            foreach (var p in s.Properties)
            {
                var f = new[]
                {
                    p.Key, p.Label, p.Category, p.Subgroup, p.Kind.ToString(), p.Default, D(p.Min), D(p.Max), D(p.Step), p.IsInteger ? "1" : "0",
                    string.Join("\u001f", p.Choices), p.ChoiceLabels is null ? null : string.Join("\u001f", p.ChoiceLabels), p.RefType,
                    p.VectorKey, p.VectorTitle, p.VectorPart, p.FileKind.ToString(), p.RelativeRoot, p.DefaultVisible ? "1" : "0",
                    p.TextEditor.ToString(), p.FileFilter, p.ShowAlpha ? "1" : "0", string.Join("\u001f", p.ModelKeys), p.Description,
                };
                sb.Append(string.Join("\t", f.Select(Esc))).Append('\n');
            }
        }
        foreach (var w in warnings.OrderBy(w => w, StringComparer.Ordinal))
            sb.Append("!").Append(Esc(w)).Append('\n');
        File.WriteAllText(output, sb.ToString(), new UTF8Encoding(false));
        Console.WriteLine($"{schemas.Count} schemas, {warnings.Count} warnings");

        // Overlays: per type, an empty seed and a seed flipping every toggle from its default.
        Apex.Editor.Models.SchemaRegistry.Populate(schemas);
        var ov = new StringBuilder();
        foreach (var name in schemas.Keys.OrderBy(k => k, StringComparer.OrdinalIgnoreCase))
        {
            var s = schemas[name];
            var flipped = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            foreach (var p in s.Properties)
                if (p.Kind == Apex.Editor.Models.PropertyKind.Toggle)
                    flipped[p.Key] = p.Default == "1" ? "0" : "1";
            foreach (var (seedName, seed) in new[] { ("empty", new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase)), ("flipped", flipped) })
                DumpOverlay(ov, name, seedName, Apex.Editor.Services.Gdf.GdfRuntime.EvaluateOverlay(name, "apex_oracle_" + name, seed));
        }
        File.WriteAllText(output + ".overlays", ov.ToString(), new UTF8Encoding(false));

        // Every button of every type's default-state overlay, clicked once on a bare asset (MessageBox answers YES).
        var services = new Services();
        var runButton = asm.GetType("Apex.Editor.Services.Gdf.GdfRuntime")!.GetMethod("RunButton", BindingFlags.NonPublic | BindingFlags.Static)!;
        var bt = new StringBuilder();
        foreach (var name in schemas.Keys.OrderBy(k => k, StringComparer.OrdinalIgnoreCase))
        {
            var s = schemas[name];
            var empty = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            var o = Apex.Editor.Services.Gdf.GdfRuntime.EvaluateOverlay(name, "apex_oracle_" + name, empty);
            if (o is null)
                continue;
            Func<string, string> valueOf = k => s.Find(k)?.Default ?? "";
            foreach (var g in o.Buttons)
                foreach (var b in g.Buttons)
                {
                    services.Messages.Clear();
                    var r = (Apex.Editor.Services.Gdf.DeffileButtonRun)runButton.Invoke(null,
                        new object?[] { name, "apex_oracle_" + name, empty, valueOf, valueOf, b, services })!;
                    bt.Append($"B\t{Esc(name)}\t{Esc(g.Name)}\t{Esc(b.Label)}\t{Esc(r.Error)}\t");
                    bt.Append(Esc(string.Join("\u001f", r.Written.OrderBy(kv => kv.Key, StringComparer.Ordinal).Select(kv => kv.Key + "=" + kv.Value)))).Append('\t');
                    bt.Append(Esc(string.Join("\u001f", r.Cleared.OrderBy(k => k, StringComparer.Ordinal)))).Append('\t');
                    bt.Append(Esc(string.Join("\u001f", r.Read.OrderBy(k => k, StringComparer.Ordinal)))).Append('\t');
                    bt.Append(Esc(r.ScrollTo)).Append('\t');
                    bt.Append(Esc(string.Join("\u001f", services.Messages))).Append('\n');
                }
        }
        File.WriteAllText(output + ".buttons", bt.ToString(), new UTF8Encoding(false));

        // Scraped defaults.
        var df = new StringBuilder();
        foreach (var path in Directory.EnumerateFiles(deffiles, "*.awi").OrderBy(p => Path.GetFileName(p), StringComparer.OrdinalIgnoreCase))
        {
            df.Append('#').Append(Path.GetFileNameWithoutExtension(path)).Append('\n');
            foreach (var (k, v) in Apex.Render.Data.Gdt.DeffileDefaults.Load(path).OrderBy(kv => kv.Key, StringComparer.Ordinal))
                df.Append(Esc(k)).Append('\t').Append(Esc(v)).Append('\n');
        }
        File.WriteAllText(output + ".defaults", df.ToString(), new UTF8Encoding(false));
    }

    static string Tweak(Apex.Render.Data.Techsets.TechsetdefTweak t) =>
        string.Join("\t", new[]
        {
            Esc(t.Element), Esc(t.Category), Esc(t.Title), D(t.SortIndex), Esc(string.Join("\u001f", t.Fields)), Esc(t.Default),
            t.Range is { } r ? $"{D(r.Min)}\u001f{D(r.Max)}\u001f{D(r.Step)}" : "␀",
        });

    /// With the install's techsetdefs beside the deffiles: the library's answers, the material schema, and material
    /// overlays for every type.
    [MethodImpl(MethodImplOptions.NoInlining)]
    public static void RunTechsets(string deffiles, string output)
    {
        var schemas = Apex.Editor.Services.Gdf.GdfSchemaLoader.LoadAll(deffiles);
        var lib = Apex.Editor.Services.Gdf.Techsetdefs.Library!;
        var sb = new StringBuilder();
        foreach (var c in lib.MaterialCategories)
        {
            sb.Append($"C\t{Esc(c)}\n");
            foreach (var t in lib.MaterialTypesIn(c))
                sb.Append($"T\t{Esc(c)}\t{Esc(t)}\n");
        }
        foreach (var c in lib.MaterialCategories)
            foreach (var t in lib.MaterialTypesIn(c))
                foreach (var w in lib.TweaksOf(t))
                    sb.Append($"W\t{Esc(t)}\t{Tweak(w)}\n");
        foreach (var (field, w) in lib.TweakUnion)
            sb.Append($"U\t{Esc(field)}\t{Tweak(w)}\n");
        File.WriteAllText(output + ".library", sb.ToString(), new UTF8Encoding(false));

        var asm = typeof(Apex.Editor.Services.Gdf.GdfSchemaLoader).Assembly;
        var programs = (System.Collections.IDictionary)asm.GetType("Apex.Editor.Services.Gdf.GdfRuntime")!
            .GetField("Programs", BindingFlags.NonPublic | BindingFlags.Static)!.GetValue(null)!;
        var interp = asm.GetType("Apex.Editor.Services.Gdf.GdfInterpreter")!;
        var run = interp.GetMethods(BindingFlags.Public | BindingFlags.Static).First(m => m.Name == "Run" && m.GetParameters().Length == 3);
        var host = run.Invoke(null, new[] { programs["material"], "GenerateUI", null });
        var entries = (System.Collections.ICollection)host!.GetType().GetField("Entries")!.GetValue(host)!;
        var s = schemas["material"];
        var ms = new StringBuilder();
        ms.Append($"#material\t{entries.Count}\t{s.Properties.Count}\t{s.GdfName}\n");
        foreach (var p in s.Properties)
        {
            var f = new[]
            {
                p.Key, p.Label, p.Category, p.Subgroup, p.Kind.ToString(), p.Default, D(p.Min), D(p.Max), D(p.Step), p.IsInteger ? "1" : "0",
                string.Join("\u001f", p.Choices), p.ChoiceLabels is null ? null : string.Join("\u001f", p.ChoiceLabels), p.RefType,
                p.VectorKey, p.VectorTitle, p.VectorPart, p.FileKind.ToString(), p.RelativeRoot, p.DefaultVisible ? "1" : "0",
                p.TextEditor.ToString(), p.FileFilter, p.ShowAlpha ? "1" : "0", string.Join("\u001f", p.ModelKeys), p.Description,
            };
            ms.Append(string.Join("\t", f.Select(Esc))).Append('\n');
        }
        File.WriteAllText(output + ".material", ms.ToString(), new UTF8Encoding(false));

        Apex.Editor.Models.SchemaRegistry.Populate(schemas);
        var ov = new StringBuilder();
        foreach (var c in lib.MaterialCategories)
            foreach (var t in lib.MaterialTypesIn(c))
            {
                var seed = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase) { ["materialCategory"] = c, ["materialType"] = t };
                DumpOverlay(ov, "material", c + "/" + t, Apex.Editor.Services.Gdf.GdfRuntime.EvaluateOverlay("material", "apex_oracle_" + t, seed));
            }
        File.WriteAllText(output + ".materialoverlays", ov.ToString(), new UTF8Encoding(false));
        Console.WriteLine($"techsets: {lib.MaterialCategories.Count} categories");
    }

    static string J(IEnumerable<string>? xs) => xs is null ? "␀" : string.Join("\u001f", xs);
    static string Opt(double? d) => d is { } v ? D(v) : "␀";

    static void DumpOverlay(StringBuilder sb, string type, string seed, Apex.Editor.Services.Gdf.SchemaOverlay? o)
    {
        sb.Append($"@{type}\t{seed}\t{(o is null ? "null" : "ok")}\n");
        if (o is null)
            return;
        foreach (var (k, r) in o.Rules.OrderBy(kv => kv.Key, StringComparer.Ordinal))
            sb.Append($"r\t{Esc(k)}\t{(r.Visible ? 1 : 0)}\t{(r.Enabled ? 1 : 0)}\t{Esc(J(r.Choices))}\t{Esc(J(r.ChoiceLabels))}\n");
        sb.Append("q\t").Append(Esc(string.Join("\u001f", o.QueriedKeys.OrderBy(k => k, StringComparer.Ordinal)))).Append('\n');
        foreach (var (k, l) in (o.Layout ?? new Dictionary<string, Apex.Editor.Services.Gdf.EntryLayout>()).OrderBy(kv => kv.Key, StringComparer.Ordinal))
        {
            var c = l.Component;
            sb.Append($"l\t{Esc(k)}\t{Esc(l.Category)}\t{Esc(l.Title)}\t{l.Order}\t{(l.Placed ? 1 : 0)}\t{Esc(l.Subgroup)}");
            if (c is not null)
                sb.Append($"\t{Esc(c.VectorKey)}\t{Esc(c.VectorTitle)}\t{Esc(c.VectorPart)}\t{Esc(c.Default)}\t{Opt(c.Min)}\t{Opt(c.Max)}\t{Opt(c.Step)}");
            sb.Append('\n');
        }
        foreach (var g in o.Buttons)
            sb.Append($"b\t{Esc(g.Name)}\t{Esc(g.Title)}\t{Esc(g.ToolTip)}\t{Esc(g.Category)}\t{Esc(g.AnchorKey)}\t{Esc(g.NextKey)}\t{(g.Visible ? 1 : 0)}\t{(g.Enabled ? 1 : 0)}\t{Esc(string.Join("\u001f", g.Buttons.Select(b => b.Label + "\u001e" + b.Callback + "\u001e" + b.Param)))}\n");
        foreach (var (k, v) in o.UnsavedValues.OrderBy(kv => kv.Key, StringComparer.Ordinal))
            sb.Append($"u\t{Esc(k)}\t{Esc(v)}\n");
        sb.Append("s\t").Append(Esc(string.Join("\u001f", o.SavedOffSchema.OrderBy(k => k, StringComparer.Ordinal)))).Append('\n');
        var arranged = Apex.Editor.Services.Gdf.GdfRuntime.Arrange(Apex.Editor.Models.SchemaRegistry.Get(type)!, o);
        sb.Append("a\t").Append(Esc(string.Join("\u001f", arranged.Properties.Select(p => p.Key + "\u001e" + p.Category + "\u001e" + p.Label)))).Append('\n');
    }
}

sealed class Services : Apex.Editor.Services.Gdf.IDeffileButtonServices
{
    public readonly List<string> Messages = new();
    public string MessageBox(string text, string buttons)
    {
        Messages.Add(buttons + ":" + text);
        return buttons == "YESNO" ? "YES" : "OK";
    }
    public TimeSpan Waited => TimeSpan.Zero;
    public void ShowXModelInfo(string assetName) => Messages.Add("info:" + assetName);
}
