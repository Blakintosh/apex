// The C# oracle for ap-ext: runs Apex's own extension code (Apex.Editor's build) over the inputs in
// rust/crates/ap-ext/tests/fixtures and writes what it produced, in the formats ap-ext's tests compare against
// (tests/common/mod.rs writes the same dumps from the Rust port).
//
//   dotnet run --project rust/crates/ap-ext/oracle -- <fixtures> <golden dir>
//
// It reads Apex.Editor/bin/Debug/net10.0 (build Apex first) and the fixture DLLs under Apex.Shots/Fixtures/simulator,
// and only reads <fixtures>.

using System.Globalization;
using System.Numerics;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Text;
using Apex.Editor.Models;
using Apex.Editor.Services.Extensions;
using Apex.Editor.Services.Extensions.Simulation;

var bin = Path.GetFullPath(Path.Combine(Path.GetDirectoryName(Oracle.SourceFile())!, "..", "..", "..", "..", "Apex.Editor", "bin", "Debug", "net10.0"));
AppDomain.CurrentDomain.AssemblyResolve += (_, e) =>
{
    var path = Path.Combine(bin, new AssemblyName(e.Name).Name + ".dll");
    return File.Exists(path) ? Assembly.LoadFrom(path) : null;
};
Oracle.Run(args[0], args[1]);

static class Oracle
{
    public static string SourceFile([CallerFilePath] string path = "") => path;

    public static string Esc(string? s) => s is null ? "\u2400" : s.Replace("\\", "\\\\").Replace("\t", "\\t").Replace("\n", "\\n").Replace("\r", "\\r");

    public static string Unesc(string s)
    {
        var sb = new StringBuilder();
        for (var i = 0; i < s.Length; i++)
        {
            if (s[i] == '\\' && i + 1 < s.Length && s[i + 1] is '\\' or 'n' or 'r' or 't')
            {
                sb.Append(s[i + 1] switch { 'n' => '\n', 'r' => '\r', 't' => '\t', _ => '\\' });
                i++;
            }
            else
                sb.Append(s[i]);
        }
        return sb.ToString();
    }

    static string D(double d) => d.ToString("R", CultureInfo.InvariantCulture);
    static string F(float f) => BitConverter.SingleToInt32Bits(f).ToString("x8");
    static string B(bool b) => b ? "1" : "0";

    static string Def(PropertyDef p) => string.Join("\u001e", new[]
    {
        p.Key, p.Label, p.Category, p.Kind.ToString(), p.Description, p.Default, D(p.Min), D(p.Max), D(p.Step), B(p.IsInteger),
        string.Join("\u001f", p.Choices), p.ChoiceLabels is null ? null : string.Join("\u001f", p.ChoiceLabels), p.RefType, p.Extension,
    }.Select(Esc));

    [MethodImpl(MethodImplOptions.NoInlining)]
    public static void Run(string fixtures, string output)
    {
        Directory.CreateDirectory(output);
        var groups = new Dictionary<string, List<ExtensionManifest>>();
        var sb = new StringBuilder();
        foreach (var group in Directory.EnumerateDirectories(Path.Combine(fixtures, "manifests")).OrderBy(d => Path.GetFileName(d), StringComparer.Ordinal))
        {
            var (manifests, diagnostics) = ExtensionLoader.LoadAll(group);
            groups[Path.GetFileName(group)] = manifests;
            DumpGroup(sb, Path.GetFileName(group), manifests, diagnostics);
        }
        Write(output, "manifests.txt", sb);

        Write(output, "rules.txt", Rules(fixtures));
        var main = groups["main"].Concat(groups["grammar"]).Concat(groups["pass"]).Concat(groups["records"]).ToList();
        ExtensionRecordList List(string key) => main.SelectMany(m => m.Sections).SelectMany(s => s.Records).First(r => r.Def.Key == key);
        Write(output, "records.txt", Records(fixtures, List));
        IReadOnlyList<PropertyDef> Parts(string key) => main.SelectMany(m => m.Sections).SelectMany(s => s.Fields).First(f => f.Def.Key == key).Parts!;
        Write(output, "parts.txt", PartsDump(fixtures, Parts));
        Write(output, "notes.txt", Notes(fixtures, groups["notes"][0], groups["main"][0]));
        Write(output, "export.txt", Exports(fixtures, main));
        Write(output, "registry.txt", Registry(Path.Combine(fixtures, "manifests", "clash")));
        Write(output, "recoil.txt", Recoil(fixtures));
        Write(output, "image.txt", Images(Path.Combine(Path.GetDirectoryName(SourceFile())!, "..", "..", "..", "..", "Apex.Shots", "Fixtures", "simulator", "built")));
        Console.WriteLine($"wrote the goldens to {output}");
    }

    static void Write(string dir, string name, StringBuilder sb) =>
        File.WriteAllText(Path.Combine(dir, name), sb.ToString(), new UTF8Encoding(false));

    static IEnumerable<string> Lines(string fixtures, string name) =>
        File.ReadAllText(Path.Combine(fixtures, name), Encoding.UTF8).Split('\n').Where(l => l.Length > 0);

    // ── Manifests ───────────────────────────────────────────────────────

    static void DumpGroup(StringBuilder sb, string group, List<ExtensionManifest> manifests, List<ExtensionDiagnostic> diagnostics)
    {
        sb.Append($"#group\t{group}\n");
        foreach (var d in diagnostics)
            sb.Append($"!\t{d.Problem}\t{Esc(d.Extension)}\t{Esc(d.Message)}\n");
        foreach (var m in manifests)
        {
            sb.Append(string.Join("\t", new[]
            {
                "M", m.Id, m.Version, m.Title, m.OffNotice, m.Notice, string.Join("\u001f", m.Targets), m.EnabledBy,
                m.Export is { } x ? $"{x.Format}\u001f{x.Header}\u001f{x.Command}" : null,
                m.Consumer is { } cons ? $"{cons.File}\u001f{cons.Contains}" : null, m.Simulator?.Module,
            }.Select(Esc))).Append('\n');
            foreach (var n in m.Notes)
                sb.Append($"N\t{Esc(n)}\n");
            foreach (var s in m.Sections)
            {
                sb.Append($"S\t{Esc(s.Title)}\t{Esc(s.Rule?.Text)}\t{B(s.CollapsedUnlessSet)}\t{Esc(s.Notice)}\n");
                foreach (var f in s.Fields)
                {
                    sb.Append($"F\t{Def(f.Def)}\t{Esc(f.Rule?.Text)}\t{(f.Parts is null ? -1 : f.Parts.Count)}\n");
                    foreach (var p in f.Parts ?? Array.Empty<PropertyDef>())
                        sb.Append($"P\t{Def(p)}\n");
                }
                foreach (var l in s.Records)
                {
                    var display = string.Join(",", l.DisplayColumns.Select(c => c.Combine is { } g ? "g" + l.Combines.ToList().IndexOf(g) : "c" + c.Column));
                    sb.Append($"L\t{Def(l.Def)}\t{Esc(l.Base)}\t{(l.MaxRows is { } max ? max.ToString(CultureInfo.InvariantCulture) : "\u2400")}\t{Esc(l.Rule?.Text)}\t{Esc(l.After)}\t{Esc(string.Join("\u001f", l.Unique.Select(u => u.Name)))}\t{display}\n");
                    foreach (var c in l.Columns)
                        sb.Append($"C\t{Esc(c.Name)}\t{Esc(c.Prefix)}\t{B(c.Named)}\t{B(c.Optional)}\t{B(c.Hidden)}\t{Def(c.Def)}\n");
                    foreach (var k in l.Checks)
                        sb.Append($"K\t{Esc(k.Rule.Text)}\t{Esc(k.Message)}\n");
                    foreach (var g in l.Combines)
                        sb.Append($"G\t{Esc(g.Name)}\t{string.Join(",", g.Columns)}\t{Def(g.Def)}\n");
                }
                sb.Append($"I\t{Esc(string.Join("\u001f", s.Items().Select(i => i.Field?.Def.Key ?? i.List!.Def.Key)))}\n");
            }
        }
    }

    // ── Rules ───────────────────────────────────────────────────────────

    static readonly Dictionary<string, string> RuleValues = new(StringComparer.OrdinalIgnoreCase)
    {
        ["on1"] = "1", ["off0"] = "0", ["empty"] = "", ["word"] = "on", ["no"] = "off", ["n5"] = "5", ["n05"] = "0.5",
        ["neg"] = "-2", ["text"] = "abc", ["path"] = @"a\b\c", ["upper"] = "HOLD", ["nan"] = "NaN", ["inf"] = "Infinity",
        ["spaced"] = " 2 ", ["wtA"] = "x",
    };

    static StringBuilder Rules(string fixtures)
    {
        var sb = new StringBuilder();
        foreach (var raw in Lines(fixtures, "rules.txt"))
        {
            var rule = Unesc(raw);
            var parsed = VisibleWhen.Parse(rule, out var error);
            sb.Append(parsed is null
                ? $"R\t{Esc(rule)}\terr\t{Esc(error)}\n"
                : $"R\t{Esc(rule)}\tok\t{B(parsed.Evaluate(k => RuleValues.GetValueOrDefault(k)))}\t{Esc(string.Join("\u001f", parsed.Keys))}\n");
        }
        foreach (var v in new[] { "", " ", "0", "0.0", "-0", "1", "on", "OFF", "No", "false", "FALSE ", "x", "NaN", "Infinity", "1e5", " 0 ", "0x1", "\u00a00\u00a0" })
            sb.Append($"T\t{Esc(v)}\t{B(VisibleWhen.Truthy(v))}\n");
        return sb;
    }

    // ── Codecs ──────────────────────────────────────────────────────────

    static bool Exists(string type, string name) => name != "vm_missing";

    static StringBuilder Records(string fixtures, Func<string, ExtensionRecordList> list)
    {
        var sb = new StringBuilder();
        var byList = new Dictionary<string, List<RecordFields>>();
        foreach (var line in Lines(fixtures, "records.txt"))
        {
            var tab = line.IndexOf('\t');
            var l = list(line[..tab]);
            var record = Unesc(line[(tab + 1)..]);
            var f = RecordCodec.Parse(l, record);
            (byList.TryGetValue(l.Def.Key, out var rows) ? rows : byList[l.Def.Key] = new()).Add(f);
            sb.Append($"r\t{l.Def.Key}\t{Esc(record)}\n");
            sb.Append($"cells\t{Esc(string.Join("\u001f", f.Cells))}\textras\t{Esc(string.Join("\u001f", f.Extras))}\tmissing\t{string.Join("", f.MissingPrefix.Select(B))}\n");
            sb.Append($"format\t{Esc(RecordCodec.Format(l, f.Cells, f.Extras))}\t{Esc(RecordCodec.Format(l, f.Cells))}\n");
            sb.Append($"fill\t{Esc(RecordCodec.FillHidden(l, record, newRow: true))}\t{Esc(RecordCodec.FillHidden(l, record, newRow: false))}\n");
            foreach (var p in RecordCodec.Problems(l, f, Exists))
                sb.Append($"problem\t{Esc(p)}\n");
            sb.Append($"display\t{Esc(string.Join("\u001f", l.DisplayColumns.Select(c => RecordCodec.DisplayCell(l, f, c))))}\n");
            foreach (var c in l.Columns)
                sb.Append($"value\t{c.Name}\t{Esc(RecordCodec.ValueOf(l, f, c.Name))}\n");
        }
        foreach (var (key, rows) in byList.OrderBy(k => k.Key, StringComparer.Ordinal))
            sb.Append($"repeats\t{key}\t{string.Join(",", RecordCodec.Repeats(list(key), rows))}\t{Esc(RecordCodec.UniqueLabels(list(key)))}\n");
        foreach (var line in Lines(fixtures, "paste.txt"))
        {
            var tab = line.IndexOf('\t');
            var l = list(line[..tab]);
            sb.Append($"paste\t{l.Def.Key}\t{Esc(string.Join("\u001f", RecordCodec.ParseRows(l, Unesc(line[(tab + 1)..]))))}\n");
        }
        var values = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase)
        {
            ["wtKick10"] = "j", ["wtKick2"] = "b", ["wtKickPct"] = "x", ["wtKick"] = "y", ["WTKICK1"] = "a", ["wtKick01"] = "a0", ["wtKick3a"] = "z",
            ["wtKick001"] = "a00", ["wtKick999999999"] = "big", ["wtKick1000000000"] = "over", ["wtKıck4"] = "dotless",
        };
        sb.Append($"rows\t{Esc(string.Join("\u001f", RecordCodec.Rows(values, list("wtKick#")).Select(r => $"{r.Number}={r.Key}={r.Value}")))}\n");
        return sb;
    }

    static StringBuilder PartsDump(string fixtures, Func<string, IReadOnlyList<PropertyDef>> parts)
    {
        var sb = new StringBuilder();
        foreach (var line in Lines(fixtures, "parts.txt"))
        {
            var f = line.Split('\t').Select(Unesc).ToArray();
            var p = parts(f[1]);
            switch (f[0])
            {
                case "S":
                    sb.Append($"S\t{Esc(f[2])}\t{f[3]}\t{Esc(f[4])}\t{Esc(PartsCodec.Set(f[2], int.Parse(f[3]), f[4], p))}\n");
                    break;
                case "Q":
                    sb.Append($"Q\t{Esc(f[2])}\t{Esc(string.Join("\u001f", PartsCodec.Problems(p, f[2], Exists).Select(x => $"{x.Part}:{x.Message}")))}\n");
                    break;
                case "C":
                    sb.Append($"C\t{Esc(f[2])}\t{Esc(f[3])}\t{Esc(PartsCodec.Changed(p, f[2], f[3]))}\n");
                    break;
            }
        }
        return sb;
    }

    static StringBuilder Notes(string fixtures, ExtensionManifest notes, ExtensionManifest weaponTech)
    {
        var sb = new StringBuilder();
        foreach (var line in File.ReadAllText(Path.Combine(fixtures, "notes.txt"), Encoding.UTF8).Split('\n'))
        {
            var note = Unesc(line);
            sb.Append($"N\t{Esc(note)}\t{Esc(ExtensionKeyText.ToLabels(note, notes))}\t{Esc(ExtensionKeyText.ToLabels(note, weaponTech))}\n");
        }
        return sb;
    }

    static StringBuilder Exports(string fixtures, List<ExtensionManifest> manifests)
    {
        var sb = new StringBuilder();
        ExtensionManifest? m = null;
        string asset = "";
        var own = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        var inherited = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        void Flush()
        {
            if (m is null)
                return;
            var schema = new ExtensionSchema { Manifest = m, Sections = m.Sections };
            var text = ExtensionExporter.Write(m.Export!, asset, schema, m.EnabledBy,
                key => own.GetValueOrDefault(key) ?? inherited.GetValueOrDefault(key),
                list =>
                {
                    var rows = RecordCodec.Rows(own, list);
                    return rows.Count > 0 ? RecordCodec.Join(rows.Select(r => r.Value)) : inherited.GetValueOrDefault(list.Def.Key);
                });
            sb.Append($"E\t{m.Id}\t{asset}\t{Esc(text)}\n");
        }
        foreach (var line in Lines(fixtures, "export.txt"))
        {
            var f = line.Split('\t').Select(Unesc).ToArray();
            if (f[0].StartsWith('@'))
            {
                Flush();
                m = manifests.First(x => x.Id == f[0][1..]);
                asset = f[1];
                own.Clear();
                inherited.Clear();
            }
            else
                (f[0] == "V" ? own : inherited)[f[1]] = f[2];
        }
        Flush();
        return sb;
    }

    static StringBuilder Registry(string dir)
    {
        var sb = new StringBuilder();
        PropertyDef P(string key) => new(key, key, "General", PropertyKind.Text, "");
        SchemaRegistry.Populate(new Dictionary<string, AssetSchema>(StringComparer.OrdinalIgnoreCase)
        {
            ["weapon"] = new() { TypeName = "weapon", GdfName = "weapon.gdf", Properties = new[] { P("damage"), P("clipSize"), P("displayName") } },
            ["bulletweapon"] = new() { TypeName = "bulletweapon", GdfName = "bulletweapon.gdf", Properties = new[] { P("damage"), P("wtKick5") } },
            ["testweapon"] = new() { TypeName = "testweapon", GdfName = "testweapon.gdf", Properties = new[] { P("tsSlot1") } },
            ["xmodel"] = new() { TypeName = "xmodel", GdfName = "xmodel.gdf", Properties = new[] { P("filename") } },
        });
        ExtensionRegistry.Load(dir);
        foreach (var type in new[] { "weapon", "bulletweapon", "testweapon", "xmodel", "weapon", "nothing" })
        {
            var merged = ExtensionRegistry.For(type);
            sb.Append($"T\t{type}\t{merged.Count}\n");
            foreach (var s in merged)
                foreach (var section in s.Sections)
                    sb.Append($"X\t{s.Id}\t{Esc(section.Title)}\t{Esc(string.Join("\u001f", section.Fields.Select(f => f.Def.Key)))}\t{Esc(string.Join("\u001f", section.Records.Select(r => r.Def.Key)))}\n");
        }
        foreach (var d in ExtensionRegistry.Diagnostics)
            sb.Append($"!\t{d.Problem}\t{Esc(d.Extension)}\t{Esc(d.Message)}\n");
        ExtensionRegistry.Clear();
        SchemaRegistry.ResetToMock();
        return sb;
    }

    // ── The recoil preview's pure parts ──────────────────────────────────

    sealed class Scripted(string kind) : ISimulation
    {
        private float _v, _counter;
        public string ExtensionId => "scripted";
        public bool IsAlive => true;
        public void Reset() => _v = _counter = 0;
        public void Dispose() { }

        public SimulatorFrame Step(float dt, float ads, uint shots)
        {
            switch (kind)
            {
                case "fail":
                    return SimulatorFrame.Failed("no");
                case "counter":
                    return new SimulatorFrame(true, SimulatorParts.All, new Vector3(_counter += 1, 0, 0), default, default, default, "");
                case "adsdrift":
                    _v = (_v + shots) * MathF.Exp(-dt * 25f);
                    return new SimulatorFrame(true, SimulatorParts.All, new Vector3(-_v, _v * ads * 0.5f, 0), default, default, default, "");
                default:
                    _v = (_v + shots) * MathF.Exp(-dt * 25f);
                    return new SimulatorFrame(true, SimulatorParts.All, new Vector3(-_v, 0, 0), default, default, default, "");
            }
        }
    }

    static string Trace(SprayTrace t)
    {
        var readout = !t.HasBurst || !t.ViewSupported
            ? "—\u001f—\u001f—"
            : $"{Apex.Editor.ViewModels.WeaponPreviewViewModel.Degrees(t.Climb)}\u001f{Apex.Editor.ViewModels.WeaponPreviewViewModel.DriftOf(t.Drift)}\u001f"
              + (t.SettleMs is { } ms ? Apex.Editor.ViewModels.WeaponPreviewViewModel.Milliseconds(ms) : t.DoesNotReturn ? "doesn't return" : "—");
        string V(Vector2 v) => $"{F(v.X)}:{F(v.Y)}";
        return $"{B(t.HasBurst)} {t.Shots} {B(t.ViewSupported)} {F(t.Climb)} {F(t.Drift)} {(t.SettleMs is { } s ? F(s) : "-")} {B(t.DoesNotReturn)} "
            + $"{V(t.Current)} {t.DotCount} {t.TrailCount} {t.Version} {(t.DotCount > 0 ? V(t.Dot(0)) + "," + V(t.Dot(t.DotCount - 1)) : "-")} "
            + $"{(t.TrailCount > 0 ? V(t.TrailPoint(0)) + "," + V(t.TrailPoint(t.TrailCount - 1)) : "-")} {readout}";
    }

    static float Fl(string s) => float.Parse(s, CultureInfo.InvariantCulture);

    static StringBuilder Recoil(string fixtures)
    {
        var sb = new StringBuilder();
        RecoilDriver? d = null;
        SprayTrace t = new();
        void Step(float seconds)
        {
            SimulatorFrame? sent = null;
            float sdt = 0, sads = 0;
            uint sshots = 0;
            void OnStepped(float dt, float ads, uint shots, SimulatorFrame f) { sent = f; sdt = dt; sads = ads; sshots = shots; }
            d!.Stepped += OnStepped;
            var needs = d.Step(seconds);
            d.Stepped -= OnStepped;
            if (sent is { } f)
                t.Add(sdt, sshots, f);
            if (!needs)
                t.Rest();
            sb.Append($"D {B(needs)} {(sent is { } g ? $"{F(sdt)} {F(sads)} {sshots} {B(g.Ok)} {F(g.ViewAngles.X)} {F(g.ViewAngles.Y)}" : "-")} {d.Rounds} {F(d.Ads)} {B(d.IsTriggerHeld)} | {Trace(t)}\n");
        }
        foreach (var raw in Lines(fixtures, "recoil.txt"))
        {
            var w = raw.Split(' ');
            var times = w.Length > 1 && w[^1].StartsWith('x') ? int.Parse(w[^1][1..]) : 1;
            switch (w[0])
            {
                case "scenario":
                    sb.Append($"#{raw}\n");
                    d = new RecoilDriver();
                    t = new SprayTrace();
                    if (w[2] != "none")
                        d.Simulation = new Scripted(w[2]);
                    break;
                case "spray":
                    sb.Append($"#{raw}\n");
                    t = new SprayTrace();
                    break;
                case "fire": d!.FireTime = Fl(w[1]); break;
                case "adsin": d!.AdsInTime = Fl(w[1]); break;
                case "adsout": d!.AdsOutTime = Fl(w[1]); break;
                case "press": d!.PressTrigger(); break;
                case "release": d!.ReleaseTrigger(); break;
                case "aim": d!.AimDownSights = w[1] == "1"; break;
                case "reset": d!.Reset(); sb.Append($"reset {B(d.NeedsFrames)}\n"); break;
                case "step":
                    for (var i = 0; i < times; i++)
                        Step(Fl(w[1]));
                    break;
                case "run":
                    for (var i = 0; i < 64 * 60 && d!.NeedsFrames; i++)
                        Step(Fl(w[1]));
                    break;
                case "add":
                    for (var i = 0; i < times; i++)
                    {
                        var parts = w.Length > 5 && w[5] == "gun" ? SimulatorParts.GunAngles : SimulatorParts.All;
                        t.Add(Fl(w[1]), uint.Parse(w[2]), new SimulatorFrame(true, parts, new Vector3(Fl(w[3]), Fl(w[4]), 0), default, default, default, ""));
                        sb.Append($"A | {Trace(t)}\n");
                    }
                    break;
                case "rest": t.Rest(); sb.Append($"rest | {Trace(t)}\n"); break;
                case "clear": t.Clear(); sb.Append($"clear | {Trace(t)}\n"); break;
                case "fail": t.Add(0.01f, 1, SimulatorFrame.Failed("no")); sb.Append($"fail | {Trace(t)}\n"); break;
                case "random":
                {
                    var x = uint.Parse(w[1]);
                    var count = int.Parse(w[2]);
                    uint Next() { x = unchecked(x * 1103515245u + 12345u); return x >> 16; }
                    float[] dts = { 1 / 60f, 1 / 64f, 0.004f, 0.1f };
                    for (var i = 0; i < count; i++)
                    {
                        var dt = dts[Next() % 4];
                        var r = Next();
                        var shots = r % 9 == 0 ? 1 + (r >> 4) % 2 : 0;
                        var pitch = -((Next() % 4000) / 1000f);
                        var yaw = ((int)(Next() % 2001) - 1000) / 1000f;
                        t.Add(dt, shots, new SimulatorFrame(true, SimulatorParts.All, new Vector3(pitch, yaw, 0), default, default, default, ""));
                        if (i % 500 == 499)
                            t.Rest();
                        if (i % 97 == 0 || i == count - 1)
                            sb.Append($"R {i} | {Trace(t)}\n");
                    }
                    break;
                }
            }
        }
        foreach (var v in new[] { 0f, 3.24f, 3.25f, 3.35f, -1f, 0.05f, 0.15f, 2.5f, 1e6f })
            sb.Append($"deg {F(v)} {Apex.Editor.ViewModels.WeaponPreviewViewModel.Degrees(v)} {Apex.Editor.ViewModels.WeaponPreviewViewModel.DriftOf(v)} {Apex.Editor.ViewModels.WeaponPreviewViewModel.DriftOf(-v)} {Apex.Editor.ViewModels.WeaponPreviewViewModel.Milliseconds(v * 100)}\n");
        return sb;
    }

    // ── Module images ────────────────────────────────────────────────────

    static StringBuilder Images(string dir)
    {
        var sb = new StringBuilder();
        foreach (var path in Directory.GetFiles(dir, "*.dll").OrderBy(p => Path.GetFileName(p), StringComparer.Ordinal))
        {
            var bytes = File.ReadAllBytes(path);
            var name = Path.GetFileName(path);
            sb.Append($"I\t{name}\t{Esc(ModuleImage.Problem(bytes))}\t{Esc(ModuleImage.Imports(bytes) is { } i ? string.Join("\u001f", i) : null)}\n");
            foreach (var cut in new[] { 0x40, 0x80, 0x100, 0x180, 0x200, 0x300, 0x400, bytes.Length / 2, bytes.Length - 1 })
                if (cut < bytes.Length)
                    sb.Append($"cut\t{name}\t{cut}\t{Esc(ModuleImage.Problem(bytes[..cut]))}\n");
            for (var k = 0; k < 64; k++)
            {
                var copy = (byte[])bytes.Clone();
                var at = (int)(((long)k * 7919 + 13) % copy.Length);
                copy[at] ^= 0xFF;
                sb.Append($"flip\t{name}\t{at}\t{Esc(ModuleImage.Problem(copy))}\n");
            }
        }
        return sb;
    }
}
