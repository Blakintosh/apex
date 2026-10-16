// The C# oracle for ap-render-data's shaders and techsets: runs Apex's own Apex.Render.Data (Apex.Editor's build) over
// a BO3 install, read only, and writes what it produced in the formats tests/shaders_corpus.rs and
// tests/techsets_corpus.rs compare against.
//
//   dotnet run --project rust/crates/ap-render-data/oracle-techsets -- <install root> <out prefix>
//
// writes <out>.techsets (every techsetdef per prefix: globals, elements, techniques, stages, states, warnings, the
// elements evaluated over material.awi's defaults and every technique bound to the shader cache), <out>.materials
// (up to five GDT materials per material type, evaluated and bound), <out>.shaders (every shader cache entry's deps
// and DXBC reflection) and <out>.library (the material editor's answers, in ap-gdf's format). The shader cache is
// read APE-only: nothing is compiled or written. Build Apex first (it reads Apex.Editor/bin/Debug/net10.0). The dumps
// hold Activision's data, so they stay out of the repository.

using System.Globalization;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Text;
using Apex.Render.Data;
using Apex.Render.Data.Conversion;
using Apex.Render.Data.Gdt;
using Apex.Render.Data.IO;
using Apex.Render.Data.Shaders;
using Apex.Render.Data.Techsets;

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

    static string Esc(string? s) => s is null ? "\u2400" : s.Replace("\\", "\\\\").Replace("\t", "\\t").Replace("\n", "\\n").Replace("\r", "\\r");
    static string D(double d) => d.ToString("R", CultureInfo.InvariantCulture);
    static string F(float f) => D(f);
    static string B(bool b) => b ? "1" : "0";
    static string Defs(IEnumerable<ShaderDefine> d) => Esc(string.Join("\u001f", d.Select(x => x.Name + "=" + x.Value)));
    static string Binds(IEnumerable<GdtBinding> b) => Esc(string.Join("\u001e", b.Select(x => x.Field + "\u001f" + (x.Default ?? "\u2400"))));

    static string Fnv(byte[] bytes)
    {
        ulong h = 0xcbf29ce484222325;
        foreach (var b in bytes)
        {
            h ^= b;
            h *= 0x100000001b3;
        }
        return $"{bytes.Length}:{h:x16}";
    }

    static string Error(Exception e) => $"{e.GetType().Name}\t{Esc(e.Message)}";

    [MethodImpl(MethodImplOptions.NoInlining)]
    public static void Run(string root, string output)
    {
        var install = ToolsGfxInstall.FromRoot(root);
        var scratch = Path.Combine(Path.GetDirectoryName(Path.GetFullPath(output))!, "oracle-apex-cache");
        var shaders = new ShaderCache(install, new ApexToolsGfxCache(scratch), new CachePolicy(UseApexCache: false, ConvertMissing: false));
        var lib = new TechsetdefLibrary(install);
        var defaults = DeffileDefaults.ForType(install, "material");

        var sb = new StringBuilder();
        foreach (var file in lib.Files)
        {
            var name = Path.GetFileNameWithoutExtension(file);
            if (lib.FindFile(name) != file)
                continue;
            Techset t0;
            try
            {
                t0 = lib.Load(name, MaterialType.None);
            }
            catch (Exception e)
            {
                sb.Append($"#T\t{Esc(name)}\t\n!\t{Error(e)}\n");
                continue;
            }
            foreach (var mt in new[] { MaterialType.None }.Concat(t0.Globals.AvailablePrefixes).Distinct())
            {
                Techset t;
                try
                {
                    t = lib.Load(name, mt);
                }
                catch (Exception e)
                {
                    sb.Append($"#T\t{Esc(name)}\t{MaterialTypes.Prefix(mt)}\n!\t{Error(e)}\n");
                    continue;
                }
                DumpTechset(sb, lib, t);
                DumpEvaluation(sb, t, defaults);
                DumpBindings(sb, shaders, t, defaults);
                foreach (var w in t.Warnings)
                    sb.Append($"W\t{Esc(w)}\n");
            }
        }
        File.WriteAllText(output + ".techsets", sb.ToString(), new UTF8Encoding(false));

        DumpMaterials(output + ".materials", install, lib, shaders, defaults);
        DumpShaders(output + ".shaders", install);
        DumpLibrary(output + ".library", lib);
    }

    static void DumpTechset(StringBuilder sb, TechsetdefLibrary lib, Techset t)
    {
        sb.Append($"#T\t{Esc(t.Name)}\t{MaterialTypes.Prefix(t.MaterialType)}\n");
        foreach (var f in t.Files)
            sb.Append($"F\t{Esc(Path.GetRelativePath(lib.Root, f).Replace('\\', '/'))}\n");
        var g = t.Globals;
        sb.Append($"G\t{Esc(g.Category)}\t{Esc(g.DisplayName)}\t{Esc(g.RenderFlagsName)}\t{(uint)g.RenderFlags:x}\t" +
                  $"{string.Join(" ", g.AvailablePrefixes.Select(MaterialTypes.Prefix))}\t{B(g.Deprecated)}\t{B(g.GameOnly)}\t{B(g.RadiantOnly)}\n");
        foreach (var e in t.Elements)
        {
            switch (e)
            {
                case TextureElement x:
                    sb.Append($"E\tT\t{Esc(x.Name)}\t{Binds(x.GdtBindings)}\t{Binds(x.Image is null ? [] : [x.Image])}\t{Esc(x.LiteralImage)}\t" +
                              $"{Esc(string.Join("\u001f", x.Semantics))}\t{string.Join(",", x.Classes.Select(c => (int)c))}\t{Esc(x.Usage)}\t{B(x.IsRef)}\n");
                    break;
                case SamplerElement x:
                    sb.Append($"E\tS\t{Esc(x.Name)}\t{Binds(x.GdtBindings)}\n");
                    break;
                case ConstantElement x:
                    sb.Append($"E\tC{(int)x.Kind}\t{Esc(x.Name)}\t{Binds(x.GdtBindings)}\t{Esc(x.ExpressionTemplate)}\n");
                    break;
            }
        }
        foreach (var q in t.Techniques)
        {
            sb.Append($"Q\t{Esc(q.Name)}\t{(q.Slot is { } s ? (int)s : -1)}\t{Esc(q.Parent)}\t{Esc(q.StateName)}\t{Esc(q.Source)}\t{Defs(q.TechniqueDefines)}\n");
            foreach (var st in q.Stages)
                sb.Append($"S\t{st.Key}\t{(int)st.Stage}\t{Esc(st.DeclName)}\t{Esc(st.Source)}\t{st.EntryPoint}\t{st.Target}\t{Esc(st.VertexDecl)}\t" +
                          $"{Defs(st.Defines)}\t{st.VariantKey.DefineKey.ToFileName()}\n");
            if (q.State is { } state)
                sb.Append($"ST\t{State(state)}\n");
        }
    }

    static string State(StateDescription s)
    {
        string Rt(RenderTargetBlend r) => $"{B(r.BlendEnable)},{(int)r.SrcBlend},{(int)r.DestBlend},{(int)r.BlendOp},{(int)r.SrcBlendAlpha},{(int)r.DestBlendAlpha},{(int)r.BlendOpAlpha},{(int)r.WriteMask}";
        string Face(StencilFaceDescription f) => $"{(int)f.FailOp},{(int)f.DepthFailOp},{(int)f.PassOp},{(int)f.Function}";
        var d = s.DepthStencil;
        var r = s.Rasterizer;
        return $"{Esc(s.Name)}\t{B(s.Blend.AlphaToCoverage)}{B(s.Blend.IndependentBlend)}|{string.Join(";", s.Blend.RenderTargets.Select(Rt))}|" +
               $"{B(d.DepthEnable)},{B(d.DepthWrite)},{(int)d.DepthFunction},{B(d.StencilEnable)},{d.StencilReadMask},{d.StencilWriteMask},{Face(d.FrontFace)},{Face(d.BackFace)}|" +
               $"{(int)r.FillMode},{(int)r.CullMode},{B(r.FrontCounterClockwise)},{r.DepthBias},{F(r.DepthBiasClamp)},{F(r.SlopeScaledDepthBias)},{B(r.DepthClipEnable)},{B(r.ScissorEnable)},{B(r.MultisampleEnable)},{B(r.AntialiasedLineEnable)}|" +
               $"{s.StencilRef}|{(int)s.PolygonOffset}";
    }

    static string Sampler(SamplerDescription d) =>
        $"{(int)d.Filter},{(int)d.AddressU},{(int)d.AddressV},{(int)d.AddressW},{F(d.MipLodBias)},{d.MaxAnisotropy},{(int)d.ComparisonFunction}," +
        $"{F(d.BorderR)},{F(d.BorderG)},{F(d.BorderB)},{F(d.BorderA)},{F(d.MinLod)},{F(d.MaxLod)}";

    static EvaluatedMaterial? DumpEvaluation(StringBuilder sb, Techset t, IReadOnlyDictionary<string, string> fields)
    {
        EvaluatedMaterial m;
        try
        {
            m = MaterialEvaluator.Evaluate(t, fields);
        }
        catch (Exception e)
        {
            sb.Append($"V!\t{Error(e)}\n");
            return null;
        }
        foreach (var c in m.Constants.Values.OrderBy(c => c.Name, StringComparer.Ordinal))
            sb.Append($"V\t{Esc(c.Name)}\t{(int)c.Kind}\t{Esc(c.Expression)}\t{string.Join(",", c.Values.Select(D))}\n");
        foreach (var x in m.Textures.Values.OrderBy(c => c.Name, StringComparer.Ordinal))
            sb.Append($"X\t{Esc(x.Name)}\t{Esc(x.ImageName)}\t{B(x.IsDefault)}\t{(int)x.Class}\t{string.Join(",", x.AllowedClasses.Select(c => (int)c))}\n");
        foreach (var p in m.Samplers.Values.OrderBy(c => c.Name, StringComparer.Ordinal))
            sb.Append($"P\t{Esc(p.Name)}\t{Esc(p.Tile)}\t{Esc(p.Filter)}\t{p.StateBits}\t{Sampler(p.Description)}\n");
        foreach (var w in m.Warnings)
            sb.Append($"VW\t{Esc(w)}\n");
        return m;
    }

    static void DumpBindings(StringBuilder sb, ShaderCache shaders, Techset t, IReadOnlyDictionary<string, string> fields, bool slotsOnly = false)
    {
        EvaluatedMaterial m;
        try
        {
            m = MaterialEvaluator.Evaluate(t, fields);
        }
        catch (Exception)
        {
            return;
        }
        foreach (var q in t.Techniques)
        {
            if (slotsOnly && q.Slot is null)
                continue;
            foreach (var st in q.Stages)
            {
                try
                {
                    var binary = shaders.Load(st.VariantKey);
                    var b = TechniqueBinder.BindStage(binary, st, m);
                    sb.Append($"B\t{Esc(q.Name)}\t{st.Key}\t{binary.Origin}\t{binary.CodeKey.ToFileName()}\t" +
                              $"{(b.MaterialConstants is { } mc ? Fnv(mc) : "\u2400")}\t" +
                              $"{Esc(string.Join(";", b.Textures.Select(x => $"{x.Binding.BindPoint}:{x.Binding.Name}={x.Texture.ImageName}")))}\t" +
                              $"{Esc(string.Join(";", b.Samplers.Select(x => $"{x.Binding.BindPoint}:{x.Binding.Name}={x.Sampler.StateBits}")))}\t" +
                              $"{Esc(string.Join("\u001f", b.Errors))}\n");
                }
                catch (Exception e)
                {
                    sb.Append($"B!\t{Esc(q.Name)}\t{st.Key}\t{Error(e)}\n");
                }
            }
        }
    }

    static void DumpMaterials(string path, ToolsGfxInstall install, TechsetdefLibrary lib, ShaderCache shaders, IReadOnlyDictionary<string, string> defaults)
    {
        var sb = new StringBuilder();
        var perType = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);
        var sourceData = Path.Combine(install.Root, "source_data");
        foreach (var gdt in Directory.EnumerateFiles(sourceData, "*.gdt", SearchOption.AllDirectories).Order(StringComparer.OrdinalIgnoreCase))
        {
            List<GdtEntry> entries;
            try
            {
                entries = GdtFile.Load(gdt);
            }
            catch (Exception)
            {
                continue;
            }
            foreach (var e in entries)
            {
                if (e.Gdf is null || !GdtEntry.IsType(e.Gdf, "material") || e.Parent is not null)
                    continue;
                var type = e.Fields.GetValueOrDefault("materialType")?.Trim();
                if (string.IsNullOrEmpty(type) || !lib.Contains(type))
                    continue;
                var seen = perType.GetValueOrDefault(type);
                if (seen >= 5)
                    continue;
                perType[type] = seen + 1;
                var fields = new Dictionary<string, string>(defaults, StringComparer.Ordinal);
                foreach (var (k, v) in e.Fields)
                    fields[k] = v;
                Techset t;
                try
                {
                    var none = lib.Load(type, MaterialType.None);
                    t = lib.Load(type, none.Globals.AvailablePrefixes.Contains(MaterialType.Model) ? MaterialType.Model : MaterialType.None);
                }
                catch (Exception ex)
                {
                    sb.Append($"#M\t{Esc(Path.GetRelativePath(sourceData, gdt))}\t{Esc(e.Name)}\t{Esc(type)}\t\n!\t{Error(ex)}\n");
                    continue;
                }
                sb.Append($"#M\t{Esc(Path.GetRelativePath(sourceData, gdt))}\t{Esc(e.Name)}\t{Esc(type)}\t{MaterialTypes.Prefix(t.MaterialType)}\n");
                foreach (var (k, v) in fields)
                    sb.Append($"f\t{Esc(k)}\t{Esc(v)}\n");
                DumpEvaluation(sb, t, fields);
                DumpBindings(sb, shaders, t, fields, slotsOnly: true);
            }
        }
        File.WriteAllText(path, sb.ToString(), new UTF8Encoding(false));
    }

    static void DumpShaders(string path, ToolsGfxInstall install)
    {
        var sb = new StringBuilder();
        foreach (var folder in Directory.EnumerateDirectories(install.ShaderCacheDir).Order(StringComparer.Ordinal))
        {
            foreach (var deps in Directory.EnumerateFiles(folder, "*_deps.lz4").Order(StringComparer.Ordinal))
            {
                sb.Append($"#S\t{Esc(Path.GetFileName(folder))}/{Esc(Path.GetFileName(deps))}\n");
                ShaderDepsFile d;
                try
                {
                    d = ShaderDepsFile.Parse(Lz4Container.ReadFile(deps), deps);
                }
                catch (Exception e)
                {
                    sb.Append($"D!\t{Error(e)}\n");
                    continue;
                }
                sb.Append($"D\t{Esc(d.Root.Path)}\t{d.Root.Signature.ToDigestHex()}\t{d.Includes.Count}\t{d.CodeHash.ToFileName()}\n");
                foreach (var i in d.Includes)
                    sb.Append($"I\t{Esc(i.Path)}\t{i.Signature.ToDigestHex()}\n");
                var stem = Path.GetFileName(deps)[..^"_deps.lz4".Length];
                var blob = Path.Combine(folder, stem[..^32] + d.CodeHash.ToFileName() + ".lz4");
                if (!File.Exists(blob))
                {
                    sb.Append("NOBLOB\n");
                    continue;
                }
                byte[] dxbc;
                DxbcReflection r;
                try
                {
                    var payload = Lz4Container.ReadFile(blob);
                    dxbc = ExtractDxbc(payload, blob);
                    r = DxbcReflection.Parse(dxbc);
                }
                catch (Exception e)
                {
                    sb.Append($"R!\t{Error(e)}\n");
                    continue;
                }
                sb.Append($"R\t{r.MajorVersion}\t{r.MinorVersion}\t{r.ProgramType}\t{Fnv(dxbc)}\n");
                foreach (var b in r.Bindings)
                    sb.Append($"b\t{Esc(b.Name)}\t{(int)b.Type}\t{(int)b.Dimension}\t{b.BindPoint}\t{b.BindCount}\t{b.Flags}\t{b.ReturnType}\t{b.NumSamples}\n");
                foreach (var c in r.ConstantBuffers)
                {
                    sb.Append($"c\t{Esc(c.Name)}\t{c.Size}\t{c.Type}\n");
                    foreach (var v in c.Variables)
                        sb.Append($"v\t{Esc(v.Name)}\t{v.StartOffset}\t{v.Size}\t{B(v.IsUsed)}\t{v.TypeClass}\t{(int)v.Type}\t{v.Rows}\t{v.Columns}\t{v.Elements}\n");
                }
                foreach (var e in r.Inputs)
                    sb.Append($"i\t{Esc(e.SemanticName)}\t{e.SemanticIndex}\t{e.SystemValue}\t{e.ComponentType}\t{e.Register}\t{e.Mask}\t{e.ReadWriteMask}\n");
                foreach (var e in r.Outputs)
                    sb.Append($"o\t{Esc(e.SemanticName)}\t{e.SemanticIndex}\t{e.SystemValue}\t{e.ComponentType}\t{e.Register}\t{e.Mask}\t{e.ReadWriteMask}\n");
                foreach (var b in r.Bindings.Where(b => b.Type == ShaderInputType.CBuffer))
                {
                    ulong mask = 0;
                    for (int vec4 = 0; vec4 < 16; vec4++)
                        for (int comp = 0; comp < 4; comp++)
                            if (DxbcConstantReads.Reads(dxbc, b.BindPoint, vec4, comp))
                                mask |= 1UL << (vec4 * 4 + comp);
                    sb.Append($"k\t{Esc(b.Name)}\t{b.BindPoint}\t{mask:x16}\n");
                }
            }
        }
        File.WriteAllText(path, sb.ToString(), new UTF8Encoding(false));
    }

    /// ShaderCache.ExtractDxbc (internal there): u32 size, then the container, whose own size field is authoritative.
    static byte[] ExtractDxbc(byte[] payload, string label)
    {
        if (payload.Length < 8 + 32 || payload[4] != 'D' || payload[5] != 'X' || payload[6] != 'B' || payload[7] != 'C')
            throw new InvalidDataException($"No DXBC container in {label}.");
        int size = BitConverter.ToInt32(payload, 4 + 24);
        if (size <= 0 || size > payload.Length - 4)
            throw new InvalidDataException($"DXBC size {size} out of range in {label}.");
        return payload.AsSpan(4, size).ToArray();
    }

    static string Tweak(TechsetdefTweak t) =>
        string.Join("\t", new[]
        {
            Esc(t.Element), Esc(t.Category), Esc(t.Title), D(t.SortIndex), Esc(string.Join("\u001f", t.Fields)), Esc(t.Default),
            t.Range is { } r ? $"{D(r.Min)}\u001f{D(r.Max)}\u001f{D(r.Step)}" : "\u2400",
        });

    static void DumpLibrary(string path, TechsetdefLibrary lib)
    {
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
        File.WriteAllText(path, sb.ToString(), new UTF8Encoding(false));
    }
}
