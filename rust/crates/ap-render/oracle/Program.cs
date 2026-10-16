// The C# oracle for ap-render: renders the cases in cases.txt with Apex 0.4.4's own renderer (Apex.Render, real D3D11,
// APE's shaders from the install) offscreen to PNGs, and writes manifest.txt with the exact camera of each, so the Rust
// test (tests/oracle.rs) can draw the same frames and compare them pixel by pixel.
//
//   dotnet run -c Release --project rust/crates/ap-render/oracle -- <BO3 install> <cases.txt> <out dir>
//
// The renders are Activision content: keep the out dir out of the repository. APE's caches are read only; anything
// converted goes to a temporary Apex cache (never %LOCALAPPDATA%\Apex). Run with APEX_TOOLSGFX_CACHE=ape-only to
// compare the renderers alone.

using System.Globalization;
using System.Numerics;
using Apex.Render.Assets;
using Apex.Render.Data;
using Apex.Render.Data.Animation;
using Apex.Render.Data.Assets;
using Apex.Render.Data.Conversion;
using Apex.Render.Data.Lighting;
using Apex.Render.Device;
using Apex.Render.Offscreen;
using Apex.Render.Presentation;
using Apex.Render.Scene;
using Avalonia.Threading;

if (args.Length < 3)
{
    Console.Error.WriteLine("usage: <BO3 install> <cases.txt> <out dir>");
    return 2;
}
var (root, casesPath, outDir) = (args[0], args[1], args[2]);
Directory.CreateDirectory(outDir);
SynchronizationContext.SetSynchronizationContext(new AvaloniaSynchronizationContext());

var install = ToolsGfxInstall.FromRoot(root);
var cacheRoot = Path.Combine(Path.GetTempPath(), "ap-render-oracle-cache");
var data = new ToolsGfxData(install, apexCache: new ApexToolsGfxCache(cacheRoot));
var env = PreviewEnvironment.Load(data);
var gfx = GfxDevice.CreateDefault();
Console.WriteLine($"adapter {gfx.AdapterName}, policy {data.Policy}");

var manifest = new List<string>();
foreach (var raw in File.ReadAllLines(casesPath))
{
    var line = raw.Trim();
    if (line.Length == 0 || line.StartsWith('#'))
        continue;
    var p = line.Split(' ', StringSplitOptions.RemoveEmptyEntries);
    var (kind, name, state, size) = (p[0], p[1], Enum.Parse<PreviewLightState>(p[2]), int.Parse(p[3], CultureInfo.InvariantCulture));
    float t = p.Length > 4 ? float.Parse(p[4], CultureInfo.InvariantCulture) : 0f;
    try
    {
        PreparedPreviewModel model;
        PreviewCamera camera;
        IPreviewPose? pose = null;
        var file = kind == "anim" ? $"{kind}-{name}-{state}-{size}-{p[4]}.png" : $"{kind}-{name}-{state}-{size}.png";
        switch (kind)
        {
            case "model":
                model = PreviewModelLoader.Prepare(data, name, new PreviewModelOptions { SkipBrokenMaterials = true });
                camera = ThreeQuarter(model);
                break;
            case "material":
                model = PreviewModelLoader.PrepareMeshes(data, name, [Shapes.Sphere(name)],
                    options: new PreviewModelOptions { SkipBrokenMaterials = true, DecalUnderlay = true });
                camera = new PreviewCamera(new Vector3(-50, 0, 10), 10, 0);
                break;
            case "anim":
            {
                var f = (data.Gdt.Find(name, "xanim") ?? throw new FileNotFoundException($"xanim {name}")).Fields;
                model = PreviewModelLoader.Prepare(data, f["previewModel"], new PreviewModelOptions { SkipBrokenMaterials = true });
                var clip = LoadClip(data, name, f);
                var p2 = new AnimPreviewPose(model, clip) { NormalizedTime = t };
                pose = p2;
                var (min, max) = p2.FramingBounds ?? (model.BoundsMin, model.BoundsMax);
                camera = Framed(min, max);
                break;
            }
            default:
                throw new InvalidDataException($"unknown case kind '{kind}'");
        }
        var frame = Shoot(env, gfx, model, pose, camera, state, size, out int tris);
        PngWriter.WriteRgba8(Path.Combine(outDir, file), size, size, frame);
        manifest.Add(string.Join(' ', file, kind, name, state, size.ToString(CultureInfo.InvariantCulture),
            X(camera.Position.X), X(camera.Position.Y), X(camera.Position.Z), X(camera.PitchDegrees), X(camera.YawDegrees),
            X(camera.RollDegrees), X(camera.FovDegrees), X(t)));
        Console.WriteLine($"ok    {file}: {tris} tris, {model.Warnings.Count} warnings");
    }
    catch (Exception ex)
    {
        Console.WriteLine($"FAIL  {line}: {ex.Message}");
    }
}
File.WriteAllLines(Path.Combine(outDir, "manifest.txt"), manifest);
gfx.Dispose();
return 0;

/// <summary>APE's framing (ToolsGfxPreviewViewport.FrameModel): the bounds' centre at radius / tanHalfFovY, 22.5° down.</summary>
static PreviewCamera Framed(Vector3 min, Vector3 max)
{
    var target = (min + max) * 0.5f;
    var radius = MathF.Max((max - min).Length() * 0.5f, 0.01f);
    var distance = radius / PreviewCamera.Default.TanHalfFovY;
    PreviewViewMath.AngleVectors(22.5f, 0f, 0f, out var forward, out _, out _);
    return new PreviewCamera(target - forward * distance, 22.5f, 0f);
}

/// <summary>AnimPreviewSource.LoadClip's cache path (APE's parity mode).</summary>
static AnimClip LoadClip(ToolsGfxData data, string animName, IReadOnlyDictionary<string, string> f)
{
    static bool IsSet(string v) => v.Trim() is { Length: > 0 } x && x != "0";
    var typeText = f.GetValueOrDefault("type", "relative").Trim();
    var type = Apex.Render.Data.Animation.XAnimTypes.Parse(typeText) ?? Apex.Render.Data.Animation.XAnimType.Relative;
    var animFile = f.GetValueOrDefault("filename", "").Trim();
    var animBin = animFile.Length > 0 ? data.Models.ResolveXAnimExportPath(animFile) : null;
    var modelBin = data.Models.ResolveModelExportPath(f.GetValueOrDefault("model", "").Trim());
    var loc = data.Models.FindXAnim(animName, animBin, typeText, IsSet(f.GetValueOrDefault("looping", "0")), IsSet(f.GetValueOrDefault("useBones", "0")),
        f.GetValueOrDefault("node", ""), ModelCacheLocator.XModelName(modelBin), modelBin) ?? throw new FileNotFoundException($"no xanim cache for {animName}");
    return new Apex.Render.Data.Animation.XAnimClip(XAnimData.Load(loc.Path), type);
}

static string X(float f) => BitConverter.SingleToUInt32Bits(f).ToString("x8", CultureInfo.InvariantCulture);

/// <summary>The C# shooter's three-quarter view (Apex.Shots `OffscreenShooter.ThreeQuarter`).</summary>
static PreviewCamera ThreeQuarter(PreparedPreviewModel model)
{
    var c = (model.BoundsMin + model.BoundsMax) * 0.5f;
    var r = (model.BoundsMax - model.BoundsMin).Length() * 0.5f;
    var eye = c + new Vector3(1.4f * r, -1.3f * r, 0.6f * r);
    var d = Vector3.Normalize(c - eye);
    return new PreviewCamera(eye, -MathF.Asin(d.Z) * 180f / MathF.PI, MathF.Atan2(d.Y, d.X) * 180f / MathF.PI);
}

/// <summary>Draws until the frame stops changing (the GPU copies of the model and the sky arrive through the
/// dispatcher), as Apex.Shots' `OffscreenShooter` does; returns RGBA8.</summary>
static byte[] Shoot(PreviewEnvironment env, GfxDevice gfx, PreparedPreviewModel model, IPreviewPose? pose, PreviewCamera camera,
    PreviewLightState state, int size, out int triangles)
{
    env.Sky(state);
    using var texture = gfx.Device.CreateTexture2D(new Vortice.Direct3D11.Texture2DDescription
    {
        Width = (uint)size, Height = (uint)size, ArraySize = 1, MipLevels = 1, Format = Vortice.DXGI.Format.B8G8R8A8_UNorm,
        SampleDescription = new Vortice.DXGI.SampleDescription(1, 0), Usage = Vortice.Direct3D11.ResourceUsage.Default,
        BindFlags = Vortice.Direct3D11.BindFlags.RenderTarget | Vortice.Direct3D11.BindFlags.ShaderResource,
    });
    using var rtv = gfx.Device.CreateRenderTargetView(texture);
    var renderer = new PreviewSceneRenderer(env) { LightState = state, Camera = camera };
    renderer.OnDeviceCreated(gfx);
    renderer.Model = model;
    renderer.Pose = pose;
    byte[] Draw()
    {
        renderer.Render(new D3DFrame(gfx, texture, rtv, Vortice.DXGI.Format.B8G8R8A8_UNorm, size, size, 1, TimeSpan.Zero));
        return Readback.Read(gfx, texture).Data;
    }
    byte[] previous = Draw();
    int stable = 0;
    for (int i = 0; i < 400 && stable < 3; i++)
    {
        Thread.Sleep(15);
        Dispatcher.UIThread.RunJobs();
        var next = Draw();
        bool ready = renderer.Stats.Triangles > 0 && env.IsSkyLoaded(state);
        stable = ready && next.AsSpan().SequenceEqual(previous) ? stable + 1 : 0;
        previous = next;
    }
    triangles = renderer.Stats.Triangles;
    renderer.Model = null;
    renderer.OnDeviceDestroyed();
    var rgba = new byte[previous.Length];
    for (int i = 0; i < rgba.Length; i += 4)
    {
        rgba[i] = previous[i + 2];
        rgba[i + 1] = previous[i + 1];
        rgba[i + 2] = previous[i];
        rgba[i + 3] = previous[i + 3];
    }
    return rgba;
}

/// <summary>Apex.Editor's `PreviewShapes.Sphere`, copied (the oracle doesn't reference the editor).</summary>
static class Shapes
{
    public static GpuMesh Sphere(string material, float radius = 16f, int segments = 64, int rings = 32)
    {
        var verts = new List<GenericVertex>((segments + 1) * (rings + 1));
        for (int r = 0; r <= rings; r++)
        {
            float v = (float)r / rings;
            float theta = v * MathF.PI;
            float st = MathF.Sin(theta), ct = MathF.Cos(theta);
            for (int s = 0; s <= segments; s++)
            {
                float u = (float)s / segments;
                float phi = u * 2f * MathF.PI;
                float sp = MathF.Sin(phi), cp = MathF.Cos(phi);
                var n = new Vector3(st * cp, st * sp, ct);
                var tangent = new Vector3(-sp, cp, 0f);
                var bitangent = new Vector3(ct * cp, ct * sp, -st);
                if (st < 1e-4f)
                    bitangent = Vector3.Cross(n, tangent);
                bool sign = Vector3.Dot(Vector3.Cross(n, tangent), bitangent) >= 0;
                verts.Add(new GenericVertex
                {
                    Position = n * radius,
                    Color = 0xFFFFFFFFu,
                    TexCoord = new Vector2(u * 2f, v),
                    Normal = Pack(n, 0),
                    Tangent = Pack(tangent, (sbyte)(sign ? 127 : -127)),
                    BoneWeights = GpuMesh.PackWeights(1f, 0f, 0f, 0f),
                });
            }
        }
        var indices = new List<ushort>(segments * rings * 6);
        int stride = segments + 1;
        for (int r = 0; r < rings; r++)
        {
            for (int s = 0; s < segments; s++)
            {
                int a = r * stride + s, b = a + stride;
                indices.Add((ushort)a); indices.Add((ushort)(a + 1)); indices.Add((ushort)b);
                indices.Add((ushort)(a + 1)); indices.Add((ushort)(b + 1)); indices.Add((ushort)b);
            }
        }
        var surface = new GpuSurface
        {
            Material = material,
            Vertices = verts.ToArray(),
            Indices = indices.ToArray(),
            TriangleCount = indices.Count / 3,
            RigidBone = 0,
            BoundsMin = new Vector3(-radius),
            BoundsMax = new Vector3(radius),
        };
        return new GpuMesh
        {
            Surfaces = new[] { surface },
            Bones = Array.Empty<XMeshBone>(),
            BindPose = Array.Empty<Matrix4x4>(),
            BoundsMin = surface.BoundsMin,
            BoundsMax = surface.BoundsMax,
        };
    }

    private static uint Pack(Vector3 v, sbyte w) =>
        (uint)((byte)GpuMesh.Snorm8(v.X) | (byte)GpuMesh.Snorm8(v.Y) << 8 | (byte)GpuMesh.Snorm8(v.Z) << 16 | (byte)w << 24);
}
