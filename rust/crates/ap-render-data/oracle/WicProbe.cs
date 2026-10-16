// `wic-probe <dir>` mode: writes small synthetic TIFFs covering pixel layouts whose WIC conversion to 64bppRGBA isn't a
// plain widening (16-bit grey goes through a gamma round trip, associated alpha is un-premultiplied, extra samples),
// decodes each with APE's WIC path (SourceImageLoader.LoadWic) and writes <name>.f32 (i32 w, i32 h, w*h*4 floats)
// next to <name>.tif, for ap-render-data's decoder tests.

static class WicProbe
{
    public static void Run(string dir)
    {
        Directory.CreateDirectory(dir);
        // name, width, height, bits, samples, photometric, extraSamples, sample(x, y, s)
        Probe(dir, "gray16", 256, 256, 16, 1, 1, null, (x, y, s) => y * 256 + x);
        Probe(dir, "gray8", 16, 16, 8, 1, 1, null, (x, y, s) => y * 16 + x);
        Probe(dir, "premul8", 256, 256, 8, 4, 2, [1], (x, y, s) => s < 3 ? x : y);
        Probe(dir, "premul16", 256, 256, 16, 4, 2, [1], (x, y, s) => s < 3 ? x * 257 + (y * 7 % 13) : y * 257);
        Probe(dir, "rgb8x", 16, 16, 8, 4, 2, [0], (x, y, s) => s == 3 ? 255 - (y * 16 + x) : (y * 16 + x + s * 50) % 256);
        Probe(dir, "rgb16xx", 16, 16, 16, 5, 2, [0, 0], (x, y, s) => s == 3 ? 1000 * x + y : s == 4 ? 7 : (y * 16 + x) * 200 + s);
        Probe(dir, "graya8", 16, 16, 8, 2, 1, [2], (x, y, s) => s == 0 ? y * 16 + x : 255 - x * 16);
        Probe(dir, "graya16", 16, 16, 16, 2, 1, [2], (x, y, s) => s == 0 ? (y * 16 + x) * 250 : 65535 - x * 4000);
        Probe(dir, "grayx8", 16, 16, 8, 2, 1, [0], (x, y, s) => s == 0 ? y * 16 + x : 255 - x * 16);
        Probe(dir, "rgba8u", 16, 16, 8, 4, 2, [2], (x, y, s) => s == 3 ? x * 16 : (y * 16 + x + s * 50) % 256);
        Probe(dir, "grayp8", 256, 256, 8, 2, 1, [1], (x, y, s) => s == 0 ? x : y);
        Probe(dir, "gray16wiz", 256, 256, 16, 1, 0, null, (x, y, s) => y * 256 + x);
    }

    static void Probe(string dir, string name, int w, int h, int bits, int spp, int photometric, int[]? extra, Func<int, int, int, int> sample)
    {
        var path = Path.Combine(dir, name + ".tif");
        WriteTiff(path, w, h, bits, spp, photometric, extra, sample);
        try
        {
            var img = Apex.Render.Data.Conversion.Images.SourceImageLoader.LoadWic(path);
            using var o = new BinaryWriter(File.Create(Path.Combine(dir, name + ".f32")));
            o.Write(img.Width);
            o.Write(img.Height);
            foreach (var f in img.Data) o.Write(f);
            Console.WriteLine($"{name}: ok");
        }
        catch (Exception e)
        {
            Console.WriteLine($"{name}: {e.Message}");
        }
    }

    /// A little-endian, uncompressed, single-strip, chunky TIFF.
    static void WriteTiff(string path, int w, int h, int bits, int spp, int photometric, int[]? extra, Func<int, int, int, int> sample)
    {
        var data = new MemoryStream();
        for (int y = 0; y < h; y++)
            for (int x = 0; x < w; x++)
                for (int s = 0; s < spp; s++)
                {
                    int v = sample(x, y, s);
                    if (bits == 8) data.WriteByte((byte)v);
                    else { data.WriteByte((byte)v); data.WriteByte((byte)(v >> 8)); }
                }
        var pixels = data.ToArray();
        var entries = new List<(ushort Tag, ushort Type, uint Count, uint Value)>();
        var extraData = new MemoryStream();
        const uint dataAt = 8;
        uint after = dataAt + (uint)pixels.Length;
        uint Extra(ushort[] values)
        {
            uint at = after + (uint)extraData.Length;
            foreach (var v in values) { extraData.WriteByte((byte)v); extraData.WriteByte((byte)(v >> 8)); }
            return at;
        }
        entries.Add((256, 4, 1, (uint)w));
        entries.Add((257, 4, 1, (uint)h));
        if (spp == 1) entries.Add((258, 3, 1, (uint)bits));
        else if (spp == 2) entries.Add((258, 3, 2, (uint)(bits | bits << 16)));
        else entries.Add((258, 3, (uint)spp, Extra(Enumerable.Repeat((ushort)bits, spp).ToArray())));
        entries.Add((259, 3, 1, 1));
        entries.Add((262, 3, 1, (uint)photometric));
        entries.Add((273, 4, 1, dataAt));
        entries.Add((277, 3, 1, (uint)spp));
        entries.Add((278, 4, 1, (uint)h));
        entries.Add((279, 4, 1, (uint)pixels.Length));
        entries.Add((284, 3, 1, 1));
        if (extra is not null)
            entries.Add((338, 3, (uint)extra.Length, extra.Length == 1 ? (uint)extra[0] : extra.Length == 2 ? (uint)(extra[0] | extra[1] << 16) : Extra(extra.Select(e => (ushort)e).ToArray())));
        if (extraData.Length % 2 == 1) extraData.WriteByte(0);
        uint ifdAt = after + (uint)extraData.Length;
        using var f = new BinaryWriter(File.Create(path));
        f.Write((byte)'I'); f.Write((byte)'I'); f.Write((ushort)42); f.Write(ifdAt);
        f.Write(pixels);
        f.Write(extraData.ToArray());
        f.Write((ushort)entries.Count);
        foreach (var e in entries.OrderBy(e => e.Tag))
        {
            f.Write(e.Tag); f.Write(e.Type); f.Write(e.Count);
            if (e.Type == 3 && e.Count == 1) { f.Write((ushort)e.Value); f.Write((ushort)0); }
            else f.Write(e.Value);
        }
        f.Write(0u);
    }
}
