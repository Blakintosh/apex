// The C# oracle for ap-render-data's scene data (animation, lighting, meshes): writes the synthetic fixtures the Rust tests
// read (tests/fixtures/scene) and, from Apex 0.4.4's own code, the golden they compare against, float by float.
//
//   dotnet run -c Release --project rust/crates/ap-render-data/oracle-scene -- gen  <fixtures dir>
//   dotnet run -c Release --project rust/crates/ap-render-data/oracle-scene -- eval <fixtures dir> <golden.txt>
//   dotnet run -c Release --project rust/crates/ap-render-data/oracle-scene -- led  <file.led> <summary.txt>
//   dotnet run -c Release --project rust/crates/ap-render-data/oracle-scene -- poses <list.txt> <out.txt>
//
// It reads Apex.Editor/bin/Debug/net10.0 (build Apex first). `gen` and `eval` use made-up data only; `led` reads an
// install's LED (Activision data) and its summary stays out of the repository.

using System.Numerics;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Text;
using Apex.Render.Data.Animation;
using Apex.Render.Data.Assets;
using Apex.Render.Data.Gdt;
using Apex.Render.Data.Lighting;

var bin = Path.GetFullPath(Path.Combine(Path.GetDirectoryName(Where.SourceFile())!, "..", "..", "..", "..", "Apex.Editor", "bin", "Debug", "net10.0"));
AppDomain.CurrentDomain.AssemblyResolve += (_, e) =>
{
    var path = Path.Combine(bin, new AssemblyName(e.Name).Name + ".dll");
    return File.Exists(path) ? Assembly.LoadFrom(path) : null;
};
switch (args.ElementAtOrDefault(0))
{
    case "gen": Gen.Run(args[1]); break;
    case "eval": Eval.Run(args[1], args[2]); break;
    case "led": LedSummary.Run(args[1], args[2]); break;
    case "poses": Poses.Run(args[1], args[2]); break;
    default: Console.Error.WriteLine("usage: gen <dir> | eval <dir> <golden.txt> | led <file.led> <summary.txt> | poses <list.txt> <out.txt>"); return 2;
}
return 0;

static class Where
{
    public static string SourceFile([CallerFilePath] string path = "") => path;
}

static class H
{
    public static string X(float f) => BitConverter.SingleToUInt32Bits(f).ToString("x8");
    public static string X(Vector3 v) => $"{X(v.X)} {X(v.Y)} {X(v.Z)}";
    public static string X(Vector4 v) => $"{X(v.X)} {X(v.Y)} {X(v.Z)} {X(v.W)}";
    public static string X(Quaternion q) => $"{X(q.X)} {X(q.Y)} {X(q.Z)} {X(q.W)}";
    public static string X(AnimMat m) => $"{X(m.Quat)} | {X(m.Trans)} | {X(m.TransWeight)}";
}

/// <summary>Writes the synthetic fixtures.</summary>
static class Gen
{
    static Quaternion Q(Random r, float scale = 1f)
    {
        var q = Quaternion.Normalize(new Quaternion((float)r.NextDouble() - .5f, (float)r.NextDouble() - .5f, (float)r.NextDouble() - .5f, (float)r.NextDouble() - .2f));
        return new Quaternion(q.X * scale, q.Y * scale, q.Z * scale, q.W * scale);
    }

    static Vector3 V(Random r, float range) => new(((float)r.NextDouble() - .5f) * range, ((float)r.NextDouble() - .5f) * range, ((float)r.NextDouble() - .5f) * range);

    static void Fixed(BinaryWriter w, string s, int size)
    {
        var b = new byte[size];
        Encoding.ASCII.GetBytes(s).CopyTo(b, 0);
        w.Write(b);
    }

    static void W(BinaryWriter w, Quaternion q) { w.Write(q.X); w.Write(q.Y); w.Write(q.Z); w.Write(q.W); }
    static void W(BinaryWriter w, Vector3 v) { w.Write(v.X); w.Write(v.Y); w.Write(v.Z); }

    static void Bone(BinaryWriter w, string name, int parent, Quaternion q, Vector3 t)
    {
        Fixed(w, name, 128);
        w.Write(parent);
        W(w, q);
        W(w, t);
    }

    public static void Run(string dir)
    {
        Directory.CreateDirectory(dir);
        var r = new Random(20240607);

        // ── the rig: tag_origin, j_a (root child), j_b (child of j_a), j_c (child of j_b), j_d (root child) ──
        string[] names = ["tag_origin", "j_a", "j_b", "j_c", "j_d"];
        int[] localParent = [-1, 0, 1, -1];
        var localQ = new[] { Q(r), Q(r, 1.002f), Q(r), Q(r) };
        var localT = new[] { V(r, 10), V(r, 6), V(r, 6), V(r, 4) };
        var baseMats = new List<(Quaternion Q, Vector3 T, float W)> { (Quaternion.Identity, Vector3.Zero, 2f) };
        var composed = new List<AnimMat> { AnimMat.Identity };
        for (int i = 0; i < 4; i++)
        {
            var parent = localParent[i] < 0 ? AnimMat.Identity : composed[1 + localParent[i]];
            var m = AnimRig.Compose(new AnimMat(localQ[i], localT[i], 2f), parent);
            composed.Add(m);
            baseMats.Add((m.Quat, m.Trans, m.TransWeight));
        }

        using (var ms = new MemoryStream())
        using (var w = new BinaryWriter(ms))
        {
            w.Write(5);
            for (int i = 0; i < 5; i++) Bone(w, names[i], i == 0 ? -1 : (i == 4 ? 0 : i - 1), baseMats[i].Q, baseMats[i].T);
            w.Write(2); // surfaces
            for (int s = 0; s < 2; s++)
            {
                w.Write(0x1234u + (uint)s);
                Fixed(w, s == 0 ? "mtl_synthetic_a" : "mtl_synthetic_b", 128);
                w.Write(s == 0 ? -1 : 2);
                w.Write(s == 0 ? 1u : 0u);
                W(w, new Vector3(-3, -2, -1));
                W(w, new Vector3(3, 2, 1));
                w.Write(4.5f);
                int vc = 9 + s * 3;
                w.Write(vc);
                for (int v = 0; v < vc; v++)
                {
                    w.Write((uint)(v * 3));
                    w.Write(s == 0 ? -1 : 2);
                    W(w, V(r, 8));
                    W(w, Vector3.Normalize(V(r, 2)));
                    w.Write((byte)r.Next(256)); w.Write((byte)r.Next(256)); w.Write((byte)r.Next(256)); w.Write((byte)255);
                    w.Write((float)r.NextDouble()); w.Write((float)r.NextDouble());
                    var n = Vector3.Normalize(V(r, 2));
                    W(w, n);
                    W(w, v % 4 == 3 ? -Vector3.Normalize(V(r, 2)) : Vector3.Normalize(V(r, 2)));
                    w.Write(1u);
                    float[] wt = [.5f, .3f, .15f, .05f];
                    if (v % 3 == 0) wt = [1f, 0f, 0f, 0f];
                    if (v % 3 == 1) wt = [(float)(1.0 / 3), (float)(1.0 / 3), (float)(1.0 / 3), 0f];
                    for (int k = 0; k < 4; k++) { w.Write((uint)(1 + (v + k) % 4)); w.Write(wt[k]); }
                }
                int tc = 5 + s;
                w.Write(tc);
                for (int pass = 0; pass < 4; pass++)
                    for (int t = 0; t < tc; t++)
                    {
                        int k = pass == 0 ? t : (t * (pass + 2) + pass) % tc;
                        w.Write((uint)(k % vc)); w.Write((uint)((k + 1 + pass) % vc)); w.Write((uint)((k + 2 + pass * 2) % vc)); w.Write(0xFFFFFFFFu);
                    }
                w.Write(3);
                for (int e = 0; e < 3; e++) { w.Write((uint)e); w.Write((uint)(e + 1)); }
            }
            w.Write(4);
            for (int i = 0; i < 4; i++) Bone(w, names[i + 1], localParent[i], localQ[i], localT[i]);
            w.Write(5);
            foreach (var (q, t, wt) in baseMats) { W(w, q); W(w, t); w.Write(wt); }
            w.Write(1.5f);
            w.Write(7u);
            w.Write(4);
            for (int i = 1; i < 5; i++) { W(w, new Vector3(-i, -1, -2)); W(w, new Vector3(i, 1, 2)); w.Write((uint)i); }
            File.WriteAllBytes(Path.Combine(dir, "rig.xmesh"), ms.ToArray());
        }

        // ── anims ──
        WriteAnim(r, Path.Combine(dir, "walk.xanim"), 30f, 12, 12, [("j_a", true), ("j_b", true), ("j_c", true), ("j_ghost", true)], ["j_b"], [(3u, "step_left"), (9u, "step_right")]);
        WriteAnim(r, Path.Combine(dir, "ads.xanim"), 24f, 5, 5, [("j_a", true)], [], []);

        // ── a model-space clip, as text: framerate, then per frame a line per part: name qx qy qz qw px py pz ──
        var sb = new StringBuilder("30\n");
        string[] parts = ["tag_origin", "j_a", "j_b", "j_c"];
        for (int f = 0; f < 6; f++)
        {
            sb.Append("frame\n");
            foreach (var p in parts)
            {
                var q = Q(r);
                var t = V(r, 12);
                sb.Append(System.FormattableString.Invariant($"{p} {H.X(q.X)} {H.X(q.Y)} {H.X(q.Z)} {H.X(q.W)} {H.X(t.X)} {H.X(t.Y)} {H.X(t.Z)}\n"));
            }
        }
        File.WriteAllText(Path.Combine(dir, "worldclip.txt"), sb.ToString());

        WriteLed(Path.Combine(dir, "scene.led"));

        File.WriteAllText(Path.Combine(dir, "ssi.gdt"),
            "{\r\n" +
            "\t\"synthetic_morning\" ( \"ssi.gdf\" )\r\n\t{\r\n\t\t\"pitch\" \"37.5\"\r\n\t\t\"yaw\" \"-120.25\"\r\n\t\t\"colorSRGB\" \"1 0.8 0.55 1\"\r\n\t\t\"stops\" \"1.75\"\r\n\t\t\"spec_comp\" \"-0.5\"\r\n\t\t\"penumbra_inches\" \"4\"\r\n\t\t\"skyboxmodel\" \"skybox_synth\"\r\n\t\t\"enablesun\" \"1\"\r\n\t\t\"dynamicShadow\" \"1\"\r\n\t\t\"evcmp\" \"0.5\"\r\n\t\t\"evmin\" \"-3\"\r\n\t\t\"evmax\" \"6\"\r\n\t\t\"bounceCount\" \"4\"\r\n\t}\r\n" +
            "\t\"synthetic_day\" ( \"ssi.gdf\" )\r\n\t{\r\n\t\t\"pitch\" \"80\"\r\n\t\t\"yaw\" \"15\"\r\n\t\t\"colorSRGB\" \"0.04 0.5 1\"\r\n\t\t\"stops\" \"-2\"\r\n\t\t\"spec_comp\" \"90\"\r\n\t\t\"enablesun\" \"0\"\r\n\t\t\"evmin\" \"5\"\r\n\t\t\"evmax\" \"-5\"\r\n\t\t\"bounceCount\" \"99\"\r\n\t}\r\n" +
            "\t\"synthetic_night\" ( \"ssi.gdf\" )\r\n\t{\r\n\t\t\"colorSRGB\" \"x y\"\r\n\t\t\"stops\" \"nope\"\r\n\t\t\"evmin\" \"-1\"\r\n\t\t\"evmax\" \"1\"\r\n\t\t\"bounceCount\" \"0\"\r\n\t}\r\n" +
            "}\r\n");
    }

    static void WriteAnim(Random r, string path, float fps, uint frames, int samples, (string Name, bool Animated)[] bones, string[] extraFor, (uint Frame, string Name)[] notes)
    {
        using var ms = new MemoryStream();
        using var w = new BinaryWriter(ms);
        w.Write(fps);
        w.Write(frames);
        w.Write(samples);
        var dq = Enumerable.Range(0, samples).Select(_ => Q(r)).ToArray();
        foreach (var q in dq) W(w, q);
        for (int i = 0; i < samples; i++) W(w, new Vector3(i * 1.5f, (float)Math.Sin(i), -i * .25f));
        w.Write(bones.Length);
        foreach (var (name, _) in bones)
        {
            Fixed(w, name, 128);
            w.Write(samples);
            // Adjacent samples drift a little so some pairs sit above the lerp threshold and some below.
            var q = Q(r);
            var qs = new Quaternion[samples];
            for (int i = 0; i < samples; i++)
            {
                qs[i] = i % 3 == 2 ? Q(r) : Quaternion.Normalize(new Quaternion(q.X + i * .01f, q.Y - i * .02f, q.Z, q.W));
                if (i % 5 == 4) qs[i] = new Quaternion(-qs[i].X, -qs[i].Y, -qs[i].Z, -qs[i].W);
            }
            foreach (var x in qs) W(w, x);
            for (int i = 0; i < samples; i++) W(w, V(r, 5));
            for (int i = 0; i < samples; i++)
            {
                if (extraFor.Contains(name)) { w.Write((float)i); w.Write(i * .5f); w.Write(-i * .125f); w.Write(1f); }
                else w.Write(new byte[16]);
            }
        }
        w.Write(notes.Length);
        foreach (var (f, n) in notes) { w.Write(f); Fixed(w, n, 128); }
        File.WriteAllBytes(path, ms.ToArray());
    }

    // ── LED ──
    static void Str(BinaryWriter w, string s) { w.Write((uint)s.Length); w.Write(Encoding.Latin1.GetBytes(s)); }
    static void Vec(BinaryWriter w, byte[] b, int elem) { w.Write((uint)(b.Length / elem)); w.Write(b); }
    static void U32Vec(BinaryWriter w, uint[] v) { w.Write((uint)v.Length); foreach (var x in v) w.Write(x); }
    static void V4List(BinaryWriter w, Vector4[] l) { w.Write((uint)l.Length); foreach (var v in l) { w.Write(v.X); w.Write(v.Y); w.Write(v.Z); w.Write(v.W); } }
    static byte[] Bytes(int n, int seed) { var b = new byte[n]; new Random(seed).NextBytes(b); return b; }

    static void WriteLed(string path)
    {
        var vol = new MemoryStream();
        var w = new BinaryWriter(vol);
        w.Write(1u); // volume count
        uint mask = 0b1011;
        w.Write(0x55u); w.Write(mask);
        w.Write(2048f); w.Write(0.75f); w.Write(3.5f);
        w.Write((byte)1);
        V4List(w, [new Vector4(1, 0, 0, -5), new Vector4(0, 1, 0, 7)]);
        string[] ssi = ["synthetic_morning", "synthetic_day", "synthetic_dusk", "synthetic_night"];
        for (int s = 0; s < 4; s++)
        {
            if (((mask >> s) & 1) == 0) continue;
            Str(w, ssi[s]);
            for (int i = 0; i < 16; i++) w.Write(i * .5f + s);
            w.Write(4f); w.Write(2f);
            w.Write(1.25f); w.Write(900f); w.Write(10f * s); w.Write(30f);
            w.Write(2u);
            U32Vec(w, [1u + (uint)s, 2, 3, 4, 5]);
            U32Vec(w, [9u, 8]);
            Vec(w, Bytes(11, 100 + s), 1);
            w.Write(2u); w.Write(3u);
            U32Vec(w, [10u, 20, 30, 40, 50, 60]);
            U32Vec(w, [11u, 21, 31, 41, 51, 61]);
        }
        w.Write(3u); // state infos (lump version 3 has the uuid)
        for (int i = 0; i < 3; i++) { Str(w, ssi[i]); w.Write((uint)i + 1); w.Write(new byte[16]); }
        w.Write(1u); // probes
        var cfg = new byte[188];
        var cw = new BinaryWriter(new MemoryStream(cfg));
        foreach (var f in new float[] { 1, 2, 3, 1, 0, 0, 0, 1, 0, 0, 0, 1, 10, 20, 30, 4, 5, 6, 0.5f }) cw.Write(f); // origin, axes, extents, centre
        cw.Write(16u); // reflection face size @76
        cfg[82] = 2;
        cfg[83] = 4; cfg[84] = 4; cfg[85] = 2;
        w.Write(cfg);
        for (int s = 0; s < 4; s++)
        {
            if (((mask >> s) & 1) == 0) continue;
            for (int a = 0; a < 3; a++) Vec(w, Bytes(24, 200 + a + s), 6);
            for (int a = 0; a < 3; a++) Vec(w, Bytes(48, 300 + a + s), 1);
            for (int a = 0; a < 3; a++) Vec(w, Bytes(8, 400 + a + s), 2);
            w.Write(1u); w.Write(2u); w.Write(3u);
            w.Write(2u); w.Write(2u);
            for (int m = 0; m < 2; m++) for (int f = 0; f < 6; f++) Vec(w, Bytes(16 >> m, 500 + m * 6 + f + s), 1);
            w.Write(1.5f + s);
            w.Write(0.25f); w.Write(0.5f); w.Write(0.75f);
        }
        w.Write(1u); w.Write(new byte[584]); // probe blends
        V4List(w, [new Vector4(0, 0, 1, 2)]);
        w.Write(1u); V4List(w, [new Vector4(1, 1, 1, 1), new Vector4(2, 2, 2, 2)]);
        w.Flush();

        using var ms = new MemoryStream();
        using var o = new BinaryWriter(ms);
        o.Write(new byte[] { (byte)'L', (byte)'E', (byte)'D', 0 });
        o.Write(29u); o.Write(3u);
        Str(o, "synthetic export");
        o.Write(2u);
        Str(o, "other"); o.Write(1u); Vec(o, [1, 2, 3], 1);
        Str(o, "volumes"); o.Write(3u); Vec(o, vol.ToArray(), 1);
        File.WriteAllBytes(path, ms.ToArray());
    }
}

/// <summary>Summarises an LED (parse result) as text lines the Rust side recomputes.</summary>
static class LedSummary
{
    public static void Run(string path, string output)
    {
        var sb = new StringBuilder();
        Summarize(LedFile.Load(path), sb);
        File.WriteAllText(output, sb.ToString());
    }

    static long Sum(byte[] b) { long s = 0; for (int i = 0; i < b.Length; i++) s = (s * 31 + b[i]) & 0xFFFFFFFFFFFF; return s; }
    static long Sum(uint[] b) { long s = 0; foreach (var x in b) s = (s * 31 + x) & 0xFFFFFFFFFFFF; return s; }

    public static void Summarize(LedFile led, StringBuilder sb)
    {
        sb.AppendLine($"led version={led.Version} sub={led.SubVersion} info={led.ExportInfo} lumps={string.Join(",", led.Lumps.OrderBy(l => l.Key, StringComparer.Ordinal).Select(l => $"{l.Key}:{l.Value.Version}:{l.Value.Data.Length}"))} volumes={led.Volumes.Count}");
        for (int v = 0; v < led.Volumes.Count; v++)
        {
            var vol = led.Volumes[v];
            sb.AppendLine($"vol {v} flags={vol.LightExportFlags} mask={vol.LightStateMask} split={H.X(vol.ShadowSplitDistance)} bias={H.X(vol.ShadowBiasScale)} trans={H.X(vol.TransitionTime)} stream={vol.StreamLighting} clip={vol.WorldClipPlanes.Count} vista={vol.WorldVistaClipPlanes.Count} blend={vol.ProbeBlendCount} infos={string.Join(",", vol.LightStateInfo.Select(i => $"{i.Ssi}:{i.BakeIndex}"))}");
            for (int s = 0; s < 4; s++)
            {
                var ls = vol.LightStates[s];
                if (ls is null) { sb.AppendLine($"  state {s} none"); continue; }
                var t = ls.SunShadowTree;
                sb.AppendLine($"  state {s} ssi={ls.Ssi} xf={Sum(t.WorldToSstTransform.Select(f => BitConverter.SingleToUInt32Bits(f)).ToArray())} dim={H.X(t.DimensionInTiles.X)},{H.X(t.DimensionInTiles.Y)} ipt={H.X(t.InchesPerTexel)} span={H.X(t.SpanInches)} yaw={H.X(t.Yaw)} pitch={H.X(t.Pitch)} mips={string.Join(",", t.Mips.Select(m => $"{m.Length}:{Sum(m)}"))} tile={t.TileInfo.Length}:{Sum(t.TileInfo)} mm={t.MinMaxWidth}x{t.MinMaxHeight} mins={t.MinMaxMins.Length}:{Sum(t.MinMaxMins)} maxs={t.MinMaxMaxs.Length}:{Sum(t.MinMaxMaxs)}");
            }
            for (int p = 0; p < vol.Probes.Count; p++)
            {
                var pr = vol.Probes[p];
                var c = pr.Config;
                sb.AppendLine($"  probe {p} origin={H.X(c.Origin)} axes={string.Join(";", c.Axes.Select(a => H.X(a)))} ext={H.X(c.Extents)} centre={H.X(c.Center)} radius={H.X(c.Radius)} face={c.ReflectionFaceSize} blend={c.ProbeBlendCount} vox={c.VoxelDimensions} raw={Sum(c.Raw)}");
                for (int s = 0; s < 4; s++)
                {
                    var ps = pr.States[s];
                    if (ps is null) { sb.AppendLine($"    pstate {s} none"); continue; }
                    sb.AppendLine($"    pstate {s} irrA={string.Join(",", ps.IrradianceArrays.Select(a => $"{a.Length}:{Sum(a)}"))} irrT={string.Join(",", ps.IrradianceTextures.Select(a => $"{a.Length}:{Sum(a)}"))} exp={string.Join(",", ps.ExposureArrays.Select(a => $"{a.Length}:{Sum(a)}"))} dims={string.Join(",", ps.ExposureDimensions)} refl={string.Join(",", ps.ReflectionMips.Select(m => string.Join("/", m.Select(f => $"{f.Length}:{Sum(f)}"))))} e={H.X(ps.Exposure)} avg={H.X(ps.AverageCubeColor)}");
                }
            }
        }
    }
}

/// <summary>Evaluates everything the Rust tests compare.</summary>
static class Eval
{
    static readonly float[] Times = [0f, 0.1f, 0.25f, 0.5f, 0.77f, 0.999f, 1f, 1.5f, -0.05f];

    public static void Run(string dir, string output)
    {
        var sb = new StringBuilder();
        void L(string s) => sb.AppendLine(s);

        // ── System.Numerics building blocks ──
        var rnd = new Random(99);
        for (int i = 0; i < 300; i++)
        {
            float k = i < 100 ? 1f : (i < 200 ? 20f : 0.001f);
            var q = new Quaternion(((float)rnd.NextDouble() - .5f) * k, ((float)rnd.NextDouble() - .5f) * k, ((float)rnd.NextDouble() - .5f) * k, ((float)rnd.NextDouble() - .2f) * k);
            var v = new Vector3(((float)rnd.NextDouble() - .5f) * 50, ((float)rnd.NextDouble() - .5f) * 50, ((float)rnd.NextDouble() - .5f) * 50);
            var u = Quaternion.Normalize(q);
            L($"quat {H.X(q)} | lensq={H.X(q.LengthSquared())} norm={H.X(u)} conj={H.X(Quaternion.Conjugate(q))} | v={H.X(v)} xf={H.X(Vector3.Transform(v, u))} len={H.X(v.Length())} cross={H.X(Vector3.Cross(v, new Vector3(u.X, u.Y, u.Z)))}");
            var m = Matrix4x4.CreateFromQuaternion(u);
            m.Translation = v;
            Matrix4x4.Invert(m, out var inv);
            var p = m * inv;
            L($"mat {H.X(q)} | {H.X(v)} | m={Dump(m)} | inv={Dump(inv)} | prod={Dump(p)}");
        }

        // ── the rig and the clips ──
        var mesh = XMeshData.Parse(File.ReadAllBytes(Path.Combine(dir, "rig.xmesh")), "rig");
        L($"xmesh bones={mesh.Bones.Count} surfaces={mesh.Surfaces.Count} verts={mesh.TotalVertices} tris={mesh.TotalTriangles} local={mesh.LocalBones.Count} base={mesh.BaseMats.Count} bounds={mesh.BoneBounds.Count} u120={H.X(mesh.Unknown120)} u124={mesh.Unknown124}");
        var gpu = GpuMesh.FromXMesh(mesh);
        foreach (var s in gpu.Surfaces)
        {
            L($"gpu {s.Material} tris={s.TriangleCount} rigid={s.RigidBone} bmin={H.X(s.BoundsMin)} bmax={H.X(s.BoundsMax)} indices={string.Join(",", s.Indices)}");
            foreach (var v in s.Vertices)
                L($"  vtx {H.X(v.Position)} {v.Color:x8} {H.X(v.TexCoord.X)} {H.X(v.TexCoord.Y)} {v.Normal:x8} {v.Tangent:x8} {v.BoneIndex0} {v.BoneIndex1} {v.BoneIndex2} {v.BoneIndex3} {v.BoneWeights:x8}");
            L("  bytes " + Convert.ToHexString(s.VertexBytes.ToArray()).ToLowerInvariant());
        }
        L($"gpu bounds {H.X(gpu.BoundsMin)} {H.X(gpu.BoundsMax)}");
        foreach (var bp in gpu.BindPose) L($"bindpose {Dump(bp)}");
        foreach (var x in new float[] { 0f, 0.5f, -0.5f, 0.003937f, 0.9999f, -1f, 1f, 0.3937f, -0.0039f, 0.0039f, 0.004f })
            L($"snorm {H.X(x)} {GpuMesh.Snorm8(x)}");
        foreach (var w in new[] { (0.5f, 0.3f, 0.15f, 0.05f), (1f, 0f, 0f, 0f), (0.333333f, 0.333333f, 0.333333f, 0f), (0.1f, 0.1f, 0.1f, 0.1f) })
            L($"weights {H.X(w.Item1)} {H.X(w.Item2)} {H.X(w.Item3)} {H.X(w.Item4)} {GpuMesh.PackWeights(w.Item1, w.Item2, w.Item3, w.Item4):x8}");
        var skin = BoneBuffer.SkinningMatrices(gpu.BindPose, gpu.BindPose.Select((m, i) => m * Matrix4x4.CreateTranslation(i, 1, 2)).ToArray());
        L("skinpack " + string.Join(" ", BoneBuffer.Pack(skin).Take(5 * 16).Select(H.X)));

        var sk = AnimSkeleton.From(mesh)!;
        var walkData = XAnimData.Parse(File.ReadAllBytes(Path.Combine(dir, "walk.xanim")), "walk");
        var adsData = XAnimData.Parse(File.ReadAllBytes(Path.Combine(dir, "ads.xanim")), "ads");
        L($"xanim walk fps={H.X(walkData.Framerate)} frames={walkData.FrameCount} samples={walkData.SampleCount} bones={walkData.Bones.Count} notes={string.Join(",", walkData.Notetracks.Select(n => $"{n.Frame}:{n.Name}"))}");
        L($"skeleton bones={sk.BoneCount} roots={sk.RootCount} anim={sk.IsAnimatable}");

        void Pose(string label, AnimClip clip, AnimSkeleton skeleton, params float[] times)
        {
            var pose = clip.Bind(skeleton);
            L($"bind {label} matched={pose.MatchedBones} drives={string.Join("", Enumerable.Range(0, skeleton.BoneCount).Select(b => pose.Drives(b) ? '1' : '0'))} dur={H.X(clip.Duration)}");
            var buf = new float[1024 * 16];
            foreach (var t in times)
            {
                pose.Evaluate(t, buf);
                L($"pose {label} t={H.X(t)} root={H.X(pose.Root)} world=[{string.Join(" ; ", pose.World.ToArray().Select(H.X))}] extra=[{string.Join(" ; ", pose.Extra.ToArray().Select(H.X))}] bones={string.Join(" ", buf.Take(skeleton.BoneCount * 16).Select(H.X))}");
            }
            var b = pose.PosedBoneBounds(0f);
            L($"bounds {label} {(b is { } bb ? H.X(bb.Min) + " | " + H.X(bb.Max) : "none")}");
        }

        Pose("walk.delta", new XAnimClip(walkData, XAnimType.Delta), sk, Times);
        Pose("walk.relative.nobind", new XAnimClip(walkData, XAnimType.Relative) { AddBindTranslation = false }, sk, Times);
        Pose("walk.delta3d.noroot", new XAnimClip(walkData, XAnimType.Delta3d) { ApplyRootMotion = false }, sk, 0f, 0.4f, 1f);
        Pose("ads.mpfullbody", new XAnimClip(adsData, XAnimType.MpFullbody), sk, 0f, 0.5f, 1f);

        foreach (var (name, toTime) in new[] { ("a", 1f), ("b", 0.5f) })
        {
            var blend = new AnimBlendClip(new XAnimClip(walkData, XAnimType.Delta), new XAnimClip(adsData, XAnimType.Delta), toTime);
            foreach (var wgt in new[] { 0f, 0.3f, 1f, 2f, -1f })
            {
                blend.Weight = wgt;
                Pose($"blend.{name}.w{wgt}", blend, sk, 0.4f, 0f);
            }
        }

        // a skeleton the anim shares no bone with: everything follows its parent at the bind offset
        var other = new AnimSkeleton
        {
            BoneNames = ["tag_origin", "k_a", "k_b"],
            BaseMats = [new XMeshBaseMat(Quaternion.Identity, Vector3.Zero, 2f), new XMeshBaseMat(Quaternion.Identity, new Vector3(1, 2, 3), 2f), new XMeshBaseMat(Quaternion.Identity, new Vector3(1, 5, 3), 2f)],
            ChildBones = [new XMeshBone("k_a", -1, Quaternion.Identity, new Vector3(1, 2, 3)), new XMeshBone("k_b", 0, Quaternion.Identity, new Vector3(0, 3, 0))],
        };
        Pose("walk.unmatched", new XAnimClip(walkData, XAnimType.Delta), other, 0.5f);

        // the model-space clip
        var lines = File.ReadAllLines(Path.Combine(dir, "worldclip.txt"));
        float fps = float.Parse(lines[0], System.Globalization.CultureInfo.InvariantCulture);
        var parts = new List<string>();
        var frames = new List<WorldSpaceFrame>();
        var rs = new List<Quaternion>(); var ps = new List<Vector3>();
        foreach (var line in lines.Skip(1))
        {
            if (line == "frame")
            {
                if (rs.Count > 0) { frames.Add(new WorldSpaceFrame(rs.ToArray(), ps.ToArray())); rs.Clear(); ps.Clear(); }
                continue;
            }
            var f = line.Split(' ');
            if (frames.Count == 0 && rs.Count == parts.Count) parts.Add(f[0]);
            float P(string h) => BitConverter.UInt32BitsToSingle(Convert.ToUInt32(h, 16));
            rs.Add(new Quaternion(P(f[1]), P(f[2]), P(f[3]), P(f[4])));
            ps.Add(new Vector3(P(f[5]), P(f[6]), P(f[7])));
        }
        frames.Add(new WorldSpaceFrame(rs.ToArray(), ps.ToArray()));
        foreach (var root in new[] { WorldSpaceRoot.Absolute, WorldSpaceRoot.Relative, WorldSpaceRoot.Delta })
            Pose($"world.{root}", new WorldSpaceClip(parts, fps, frames, []) { Root = root }, sk, 0f, 0.3f, 0.8f, 1f);

        // frame pairs and the clock
        foreach (var n in new[] { 0, 1, 2, 5, 12, 100 })
            foreach (var t in new[] { 0f, 0.01f, 0.5f, 0.9999f, 1f, 1.7f, -0.0001f, -0.5f })
            {
                var (fr, lt, fc) = AnimPose.FramePair(n, t);
                L($"framepair n={n} t={H.X(t)} -> {fr} {lt} {H.X(fc)}");
            }
        L($"clock {H.X(AnimClock.NormalizedTime(0.7f, 2f))} {H.X(AnimClock.NormalizedTime(5f, 2f))} {H.X(AnimClock.NormalizedTime(1f, 0f))} {H.X(AnimClock.Advance(1.9f, 0.3f, 2f))} {H.X(AnimClock.Advance(1f, 1f, 0f))} {AnimClock.DisplayFrame(12, 0.5f)} {AnimClock.DisplayFrame(30, 0.999f)}");

        // the rig
        var gun = new AnimSkeleton
        {
            BoneNames = ["tag_weapon", "j_slide", "j_mag", "j_a"],
            BaseMats = [new XMeshBaseMat(Quaternion.Identity, Vector3.Zero, 2f), new XMeshBaseMat(Quaternion.Identity, new Vector3(0, 2, 0), 2f), new XMeshBaseMat(Quaternion.Identity, new Vector3(1, 0, -3), 2f), new XMeshBaseMat(Quaternion.Identity, new Vector3(5, 5, 5), 2f)],
            ChildBones = [new XMeshBone("j_slide", -1, Quaternion.Identity, new Vector3(0, 2, 0)), new XMeshBone("j_mag", -1, Quaternion.Identity, new Vector3(1, 0, -3)), new XMeshBone("j_a", 0, Quaternion.Identity, new Vector3(5, 5, 5))],
        };
        var rig = AnimRig.Build(sk, [new AnimRigMember(gun, "j_c")]);
        L($"rig bones={string.Join(",", rig.Skeleton.BoneNames)} added={rig.AddedBones} roots={rig.Skeleton.RootCount} idx={rig.IndexOf("J_SLIDE")},{rig.IndexOf("nope")},{rig.IndexOf("TAG_WEAPON")}");
        for (int i = 0; i < rig.Skeleton.BaseMats.Count; i++)
        {
            var b = rig.Skeleton.BaseMats[i];
            L($"rig base {i} {H.X(b.Rotation)} | {H.X(b.Translation)} | {H.X(b.TransWeight)} child={(i >= rig.Skeleton.RootCount ? rig.Skeleton.ChildBones[i - rig.Skeleton.RootCount].Parent.ToString() : "-")}");
        }
        Pose("rig.walk", new XAnimClip(walkData, XAnimType.Delta), rig.Skeleton, 0f, 0.5f);
        var rigPose = new XAnimClip(walkData, XAnimType.Delta).Bind(rig.Skeleton);
        rigPose.EvaluateWorld(0.5f);
        var map = rig.Map(gun);
        var gunBones = new float[1024 * 16];
        rig.WriteSkin(rigPose, gun, map, gunBones);
        L($"rig map={string.Join(",", map)} gunskin={string.Join(" ", gunBones.Take(gun.BoneCount * 16).Select(H.X))}");
        var mm = AnimRig.BindMismatch(sk, gun);
        L($"mismatch {(mm is { } m1 ? H.X(m1.Distance) + " " + m1.Bone : "none")}");
        var mm2 = AnimRig.BindMismatch(gun, sk);
        L($"mismatch2 {(mm2 is { } m2 ? H.X(m2.Distance) + " " + m2.Bone : "none")}");
        var shifted = new AnimSkeleton
        {
            BoneNames = sk.BoneNames,
            BaseMats = sk.BaseMats.Select((b, i) => new XMeshBaseMat(b.Rotation, b.Translation + new Vector3(0.5f * i, -0.25f * i * i, 1f), b.TransWeight)).ToArray(),
            ChildBones = sk.ChildBones,
        };
        var mm4 = AnimRig.BindMismatch(sk, shifted);
        L($"mismatch4 {(mm4 is { } m4 ? H.X(m4.Distance) + " " + m4.Bone : "none")}");
        var mm3 = AnimRig.BindMismatch(sk, other);
        L($"mismatch3 {(mm3 is { } m3 ? H.X(m3.Distance) + " " + m3.Bone : "none")}");

        // SSI
        foreach (var e in GdtFile.Parse(File.ReadAllText(Path.Combine(dir, "ssi.gdt")), "ssi.gdt"))
        {
            var sun = SunParameters.FromGdt(e.Name, e.Fields);
            string ex = "";
            foreach (var p in new[] { 0.5f, 1f, 3.7f, 1e-3f })
            {
                try { ex += H.X(sun.ExposureFor(p)) + ","; }
                catch (ArgumentException) { ex += "throws,"; }
            }
            L($"ssi {e.Name} pitch={H.X(sun.Pitch)} yaw={H.X(sun.Yaw)} srgb={H.X(sun.ColorSrgb)} stops={H.X(sun.Stops)} spec={H.X(sun.SpecCompensation)} pen={H.X(sun.PenumbraInches)} sky={sun.SkyboxModel} sun={sun.EnableSun} dyn={sun.DynamicShadow} evcmp={H.X(sun.EvCompensation)} ev={H.X(sun.EvMin)},{H.X(sun.EvMax)} bounce={sun.BounceCount} intensity={H.X(sun.Intensity)} linear={H.X(sun.LinearColor)} color={H.X(sun.Color)} specscale={H.X(sun.SpecScale)} dir={H.X(sun.WorldDirection)} skyrot={H.X(sun.SkyRotation.X)} {H.X(sun.SkyRotation.Y)} exposure={ex}");
        }
        foreach (var (p, y) in new[] { (0f, 0f), (90f, 0f), (45f, 45f), (-30f, 270f), (12.5f, -200f) })
            L($"sundir {H.X(p)} {H.X(y)} {H.X(SunParameters.WorldDirectionFor(p, y))}");

        // The LED lighting states from the synthetic LED
        var led = LedFile.Load(Path.Combine(dir, "scene.led"));
        LedSummary.Summarize(led, sb);

        File.WriteAllText(output, sb.ToString());
    }

    static string Dump(Matrix4x4 m) =>
        $"{H.X(m.M11)} {H.X(m.M12)} {H.X(m.M13)} {H.X(m.M14)} {H.X(m.M21)} {H.X(m.M22)} {H.X(m.M23)} {H.X(m.M24)} {H.X(m.M31)} {H.X(m.M32)} {H.X(m.M33)} {H.X(m.M34)} {H.X(m.M41)} {H.X(m.M42)} {H.X(m.M43)} {H.X(m.M44)}";
}

/// <summary>Poses of real cache files: each list line is <c>xmesh|xanim|type</c>; the output is a hash of the bone buffer at several times.</summary>
static class Poses
{
    public static void Run(string list, string output)
    {
        var sb = new StringBuilder();
        int index = 0;
        foreach (var line in File.ReadAllLines(list))
        {
            var f = line.Split('|');
            var mesh = XMeshData.Load(f[0]);
            var data = XAnimData.Load(f[1]);
            var sk = AnimSkeleton.From(mesh)!;
            var pose = new XAnimClip(data, XAnimTypes.Parse(f[2])!.Value).Bind(sk);
            var buf = new float[sk.BoneCount * 16];
            var hashes = new List<string>();
            foreach (var t in new[] { 0f, 0.25f, 0.5f, 0.999f, 1f })
            {
                pose.Evaluate(t, buf);
                ulong h = 14695981039346656037UL;
                foreach (var x in buf)
                {
                    uint bits = BitConverter.SingleToUInt32Bits(x);
                    for (int b = 0; b < 4; b++) { h ^= (byte)(bits >> (8 * b)); h *= 1099511628211UL; }
                }
                hashes.Add(h.ToString("x16"));
            }
            sb.AppendLine($"{index++} matched={pose.MatchedBones} h={string.Join(",", hashes)}");
        }
        File.WriteAllText(output, sb.ToString());
    }
}
