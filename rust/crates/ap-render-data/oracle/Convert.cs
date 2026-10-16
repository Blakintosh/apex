// `convert` mode: converts a sample of the install's sources with Apex 0.4.4's C# converters and records, per case,
// the payload C# produced and whether it equals APE's own cache file. tests/conversion_oracle.rs converts the same
// sources in Rust and compares against both.
//
// Cases come from APE's cache: each xmesh, xbin, xanim and image cache file whose source can be found in the install
// (and, for xanims, whose GDT settings can be recovered by matching the key). Output, under <out>:
//
//   cases.tsv          kind  id  status  csharp_vs_ape  ms  ape_file  source  source2  params  decode_digest  error
//   <kind>/<id>.bin    the payload C# converted (decompressed)
//   image/<id>.pre     for BC1/BC3/BC6H/BC7 images: the levels handed to the ISPC compressor (u32 w, h, bpp; bytes)
//
// The install is only read. File signatures go to <out>/_apexcache (APEX_TOOLSGFX_CACHE_DIR), never %LOCALAPPDATA%.

using System.Collections;
using System.Collections.Concurrent;
using System.Diagnostics;
using System.Reflection;
using System.Text;
using Apex.Render.Data;
using Apex.Render.Data.Conversion.Images;
using Apex.Render.Data.Conversion.XAnim;
using Apex.Render.Data.Conversion.XModel;
using Apex.Render.Data.Hashing;
using Apex.Render.Data.IO;

static class Convert
{
    static ToolsGfxInstall Native = null!;

    sealed record Case(string Kind, string Id, string Ape, string Source, string Source2, string Params);

    public static void Run(string bo3, string output, int limit)
    {
        Directory.CreateDirectory(output);
        Environment.SetEnvironmentVariable("APEX_TOOLSGFX_CACHE_DIR", Path.Combine(Path.GetFullPath(output), "_apexcache"));
        var install = ToolsGfxInstall.FromRoot(bo3);
        // ORACLE_NATIVE_ROOT: a folder whose bin\ holds the ispc_texcomp64r.dll / openexr64r.dll to convert with
        // (copies), for an install whose own DLL was swapped.
        Native = Environment.GetEnvironmentVariable("ORACLE_NATIVE_ROOT") is { Length: > 0 } nr ? ToolsGfxInstall.FromRoot(nr) : install;
        Console.WriteLine($"native DLLs from {Native.Root}");
        var sw = Stopwatch.StartNew();
        var cases = new List<Case>();
        var kinds = Environment.GetEnvironmentVariable("ORACLE_KINDS") is { Length: > 0 } k ? k.Split(',') : ["xmesh", "xanim", "image"];
        if (kinds.Contains("xmesh")) cases.AddRange(ModelCases(install, limit));
        Console.WriteLine($"models: {cases.Count} cases ({sw.ElapsedMilliseconds} ms)");
        int before = cases.Count;
        if (kinds.Contains("xanim")) cases.AddRange(AnimCases(install, limit));
        Console.WriteLine($"anims: {cases.Count - before} cases ({sw.ElapsedMilliseconds} ms)");
        before = cases.Count;
        if (kinds.Contains("image")) cases.AddRange(ImageCases(install, limit));
        Console.WriteLine($"images: {cases.Count - before} cases ({sw.ElapsedMilliseconds} ms)");

        var lines = new ConcurrentBag<string>();
        Parallel.ForEach(cases, new ParallelOptions { MaxDegreeOfParallelism = Math.Max(2, Environment.ProcessorCount / 2) }, c =>
        {
            lines.Add(RunCase(install, output, c));
        });
        var sorted = lines.OrderBy(l => l, StringComparer.Ordinal).ToList();
        File.WriteAllText(Path.Combine(output, "cases.tsv"), string.Concat(sorted.Select(l => l + "\n")));
        foreach (var g in sorted.Select(l => l.Split('\t')).GroupBy(f => f[0]))
            Console.WriteLine($"{g.Key}: {g.Count()} cases, {g.Count(f => f[2] == "ok")} converted, {g.Count(f => f[3] == "same")} equal to APE, {g.Count(f => f[3] == "diff")} differ from APE");
        Console.WriteLine($"done in {sw.Elapsed.TotalSeconds:F0} s");
    }

    static string Clean(string s) => s.Replace('\t', ' ').Replace('\n', ' ').Replace('\r', ' ');

    static string RunCase(ToolsGfxInstall install, string output, Case c)
    {
        var sw = Stopwatch.StartNew();
        string status = "ok", vsApe = "none", error = "", digest = "";
        try
        {
            byte[] payload;
            switch (c.Kind)
            {
                case "xmesh":
                    payload = XModelConverter.ConvertXMesh(c.Source, XModelLodParameters.Default);
                    break;
                case "xbin":
                    payload = XModelConverter.ConvertXBin(c.Source);
                    break;
                case "xanim":
                {
                    var p = Params(c.Params);
                    var settings = new XAnimSettings(p["type"], p["looping"] == "1", p["useBones"] == "1", p.GetValueOrDefault("node") ?? "");
                    payload = XAnimConverter.ConvertFiles(c.Source, c.Source2, settings);
                    break;
                }
                default:
                {
                    var p = Params(c.Params);
                    var settings = ParseSettings(p["settings"]) ?? throw new InvalidDataException("bad settings dir " + p["settings"]);
                    int face = int.Parse(p["face"]);
                    var img = SourceImageLoader.Load(Native, c.Source);
                    digest = $"{img.Width}x{img.Height}:{Fnv(img.Data):x16}";
                    payload = ImageConverter.ConvertFace(Native, c.Source, settings, face);
                    var pre = PreCompression(Native, c.Source, settings, face);
                    if (pre is not null)
                        File.WriteAllBytes(Path.Combine(Dir(output, c.Kind), c.Id + ".pre"), pre);
                    break;
                }
            }
            File.WriteAllBytes(Path.Combine(Dir(output, c.Kind), c.Id + ".bin"), payload);
            if (c.Ape.Length > 0)
                vsApe = Lz4Container.ReadFile(c.Ape).AsSpan().SequenceEqual(payload) ? "same" : "diff";
        }
        catch (Exception e)
        {
            status = "error";
            error = Clean((e is TargetInvocationException t ? t.InnerException ?? e : e).Message);
        }
        return string.Join('\t', c.Kind, c.Id, status, vsApe, sw.ElapsedMilliseconds.ToString(), c.Ape, c.Source, c.Source2, c.Params, digest, error);
    }

    static string Dir(string output, string kind)
    {
        var d = Path.Combine(output, kind);
        Directory.CreateDirectory(d);
        return d;
    }

    static Dictionary<string, string> Params(string s) =>
        s.Split(';', StringSplitOptions.RemoveEmptyEntries).Select(kv => kv.Split('=', 2)).ToDictionary(kv => kv[0], kv => kv.Length > 1 ? kv[1] : "");

    static ulong Fnv(float[] data)
    {
        ulong h = 0xcbf29ce484222325ul;
        foreach (var f in data)
            h = (h ^ BitConverter.SingleToUInt32Bits(f)) * 0x100000001b3ul;
        return h;
    }

    static Dictionary<string, List<string>> Index(IEnumerable<string> roots, string pattern, bool byFileName)
    {
        var map = new Dictionary<string, List<string>>(StringComparer.OrdinalIgnoreCase);
        foreach (var root in roots.Where(Directory.Exists))
            foreach (var f in Directory.EnumerateFiles(root, pattern, SearchOption.AllDirectories))
            {
                var key = byFileName ? Path.GetFileName(f) : Path.GetFileNameWithoutExtension(f);
                if (!map.TryGetValue(key, out var list))
                    map[key] = list = new List<string>();
                list.Add(f);
            }
        foreach (var l in map.Values)
            l.Sort(StringComparer.Ordinal);
        return map;
    }

    /// `limit` items spread evenly over the list.
    static List<T> Spread<T>(List<T> items, int limit)
    {
        if (items.Count <= limit)
            return items;
        var o = new List<T>();
        for (int i = 0; i < limit; i++)
            o.Add(items[(int)((long)i * items.Count / limit)]);
        return o;
    }

    static IEnumerable<Case> ModelCases(ToolsGfxInstall install, int limit)
    {
        var index = Index([install.ModelExportDir], "*.xmodel_bin", false);
        var dirs = Directory.EnumerateDirectories(install.XMeshCacheDir).Select(Path.GetFileName).OfType<string>()
            .Where(index.ContainsKey).OrderBy(d => d, StringComparer.Ordinal).ToList();
        int n = 0;
        foreach (var dir in Spread(dirs, limit))
        {
            foreach (var src in index[dir])
            {
                var sig = CacheKeys.FileSignature(src);
                var key = CacheKeys.XMeshHash(sig, XModelLodParameters.Default);
                var ape = Path.Combine(install.XMeshCacheDir, dir, $"pct100_{key.ToFileName()}.lz4");
                var xbin = Path.Combine(install.XBinCacheDir, Path.GetFileNameWithoutExtension(src).ToLowerInvariant(), sig.ToFileName() + ".lz4");
                bool hasApe = File.Exists(ape);
                n++;
                yield return new Case("xmesh", $"m{n:D5}", hasApe ? ape : "", src, "", "");
                yield return new Case("xbin", $"m{n:D5}", File.Exists(xbin) ? xbin : "", src, "", "");
                if (hasApe)
                    break;
            }
        }
    }

    static readonly string[] AnimTypes = ["absolute", "relative", "delta", "delta3d", "additive", "mp_torso", "mp_legs", "mp_fullbody"];

    static IEnumerable<Case> AnimCases(ToolsGfxInstall install, int limit)
    {
        var anims = Index([install.XAnimExportDir], "*.xanim_bin", false);
        var models = Index([install.ModelExportDir], "*.xmodel_bin", false);
        var files = Directory.EnumerateFiles(install.XAnimCacheDir, "*.lz4", SearchOption.AllDirectories).OrderBy(f => f, StringComparer.Ordinal).ToList();
        int n = 0, noSource = 0, noSettings = 0, noModel = 0;
        foreach (var file in Spread(files, limit))
        {
            var anim = Path.GetFileName(Path.GetDirectoryName(file))!;
            var stem = Path.GetFileNameWithoutExtension(file);
            if (!stem.StartsWith(anim + "_") || stem.Length < anim.Length + 1 + 32 + 2 + 32) continue;
            if (!CacheHash.TryParseFileName(stem.AsSpan(anim.Length + 1, 32), out var animHash)
                || !CacheHash.TryParseFileName(stem.AsSpan(stem.Length - 32), out var modelHash)) continue;
            var model = stem[(anim.Length + 34)..^33];
            if (!anims.TryGetValue(anim, out var srcs)) { noSource++; continue; }
            string? found = null, prms = null;
            foreach (var src in srcs)
            {
                var sig = CacheKeys.FileSignature(src);
                foreach (var t in AnimTypes)
                    foreach (var looping in new[] { false, true })
                        foreach (var useBones in new[] { false, true })
                            if (found is null && CacheKeys.XAnimHash(sig, t, looping, useBones, "") == animHash)
                            {
                                found = src;
                                prms = $"type={t};looping={(looping ? 1 : 0)};useBones={(useBones ? 1 : 0)};node=";
                            }
            }
            if (found is null) { noSettings++; continue; }
            var modelSrc = models.GetValueOrDefault(model)?.FirstOrDefault(m => CacheKeys.FileSignature(m) == modelHash);
            if (modelSrc is null) { noModel++; continue; }
            n++;
            yield return new Case("xanim", $"a{n:D5}", file, found, modelSrc, prms!);
        }
        Console.WriteLine($"anims: {noSource} without a source, {noSettings} without matching settings, {noModel} without the model");
    }

    static IEnumerable<Case> ImageCases(ToolsGfxInstall install, int limit)
    {
        var index = Index([install.TextureAssetsDir, install.ModelExportDir], "*.*", true);
        var files = new List<(string File, string Dir, string Src, int Face, string Sig)>();
        foreach (var dir in Directory.EnumerateDirectories(install.ImageCacheDir).OrderBy(d => d, StringComparer.Ordinal))
            foreach (var f in Directory.EnumerateFiles(dir, "*.lz4").OrderBy(f => f, StringComparer.Ordinal))
            {
                var stem = Path.GetFileNameWithoutExtension(f);
                if (stem.Length < 36 || stem[^33] != '_') continue;
                var sig = stem[^32..];
                var rest = stem[..^33];
                int us = rest.LastIndexOf('_');
                if (us < 0 || !int.TryParse(rest[(us + 1)..], out int face)) continue;
                var src = rest[..us];
                if (index.ContainsKey(src) && SourceImageLoader.IsSupported(src))
                    files.Add((f, Path.GetFileName(dir), src, face, sig));
            }
        // ORACLE_IMAGE_EXT=tif,tiff,exr: only sources with these extensions (the install is mostly PNG).
        if (Environment.GetEnvironmentVariable("ORACLE_IMAGE_EXT") is { Length: > 0 } exts)
        {
            var keep = exts.Split(',').Select(e => "." + e.Trim().ToLowerInvariant()).ToHashSet();
            files = files.Where(f => keep.Contains(Path.GetExtension(f.Src).ToLowerInvariant())).ToList();
        }
        int n = 0;
        foreach (var (file, dir, src, face, sig) in Spread(files, limit))
        {
            var match = index[src].FirstOrDefault(p => CacheKeys.FileSignature(p).ToFileName() == sig);
            if (match is null) continue;
            n++;
            yield return new Case("image", $"i{n:D5}", file, match, "", $"settings={dir};face={face}");
        }
    }

    // ------------------------------------------------------------------------------------------- images

    static readonly string[] Mips = ["mipAvg", "mipLum", "mipAlpha", "mipLumAlpha", "mipMax", "mipPunchThru", "mipNone"];
    static readonly string[] Semantics = ["color", "hdrcolor", "normal", "scalar", "dualscalar", "quadscalar", "lut"];

    /// The settings a cache folder name stands for (ImageConversionSettings.SettingsDirectory read back).
    static ImageConversionSettings? ParseSettings(string dir)
    {
        var parts = dir.Split('_');
        if (parts.Length < 3) return null;
        var s = new ImageConversionSettings
        {
            ImageType = Enum.Parse<ToolsGfxImageType>(parts[0]),
            Semantic = (ToolsGfxImageSemantic)Array.IndexOf(Semantics, parts[1]),
        };
        foreach (var p in parts.Skip(2))
        {
            if (p == "uncomp") s = s with { Compression = 5 };
            else if (p == "lowColor") s = s with { Compression = 3 };
            else if (p == "noAlpha") s = s with { Compression = 4 };
            else if (p == "clampUV") s = s with { ClampU = true, ClampV = true };
            else if (p == "clampU") s = s with { ClampU = true };
            else if (p == "clampV") s = s with { ClampV = true };
            else if (p == "premul") s = s with { PremultipliedAlpha = true };
            else if (p.StartsWith("mipBase")) s = s with { MipBase = int.Parse(p[7..]) };
            else if (p.StartsWith("var")) s = s with { GlossVarianceScale = float.Parse(p[3..]) / 100f };
            else if (Array.IndexOf(Mips, p) is var m and >= 0) s = s with { MipMode = m };
            else return null;
        }
        if (s.Semantic == ToolsGfxImageSemantic.Lut) s = s with { Compression = 5 };
        return s.SettingsDirectory == dir ? s : null;
    }

    /// The levels ImageConverter.ConvertFace hands the ISPC compressor (BC1/BC3/BC6H/BC7), or null for other formats.
    /// Replays ConvertFace up to Image_GenerateMipChain and calls it (by reflection) without compression; the
    /// compressed chain is the prefix of levels down to 4 texels.
    static byte[]? PreCompression(ToolsGfxInstall install, string path, ImageConversionSettings s, int face)
    {
        if (s.Compression == 5 || s.Semantic is ToolsGfxImageSemantic.Scalar or ToolsGfxImageSemantic.DualScalar)
            return null;
        var img = SourceImageLoader.Load(install, path);
        bool isCube = s.ImageType == ToolsGfxImageType.Cube;
        int mipBase = s.MipBase;
        if (img.Width >> mipBase < 4 || img.Height >> mipBase < 4)
            mipBase = 0;
        if (isCube)
            ImageProcessing.OrientCubeFace(img, face);
        int dxgi;
        switch (s.Semantic)
        {
            case ToolsGfxImageSemantic.HdrColor: dxgi = 10; break;
            case ToolsGfxImageSemantic.QuadScalar: dxgi = 28; break;
            case ToolsGfxImageSemantic.Normal: dxgi = 28; ImageProcessing.PrepareNormals(img); break;
            case ToolsGfxImageSemantic.Lut: dxgi = 24; break;
            default:
                dxgi = 29;
                ImageProcessing.SrgbToLinear(img);
                if (s.PremultipliedAlpha) ImageProcessing.Premultiply(img);
                break;
        }
        int alphaType = isCube || s.Semantic == ToolsGfxImageSemantic.QuadScalar ? 2
            : s.Semantic == ToolsGfxImageSemantic.Color ? ImageProcessing.ComputeAlphaType(img) : 0;
        var gen = typeof(ImageConverter).GetMethod("GenerateMipChain", BindingFlags.NonPublic | BindingFlags.Static)!;
        var levels = (IList)gen.Invoke(null, [install, img, dxgi, alphaType, s, mipBase, false])!;
        var ms = new MemoryStream();
        var w = new BinaryWriter(ms);
        foreach (var l in levels)
        {
            var t = l!.GetType();
            int lw = (int)t.GetProperty("Width")!.GetValue(l)!, lh = (int)t.GetProperty("Height")!.GetValue(l)!;
            w.Write(lw);
            w.Write(lh);
            w.Write((int)t.GetProperty("BitsPerPixel")!.GetValue(l)!);
            w.Write((byte[])t.GetProperty("Data")!.GetValue(l)!);
            if (!((lw & 1) == 0 && lw > 4 && (lh & 1) == 0 && lh > 4))
                break;
        }
        w.Flush();
        return ms.ToArray();
    }
}
