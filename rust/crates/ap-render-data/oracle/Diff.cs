// `diff <ape.lz4> <payload.bin>` mode: where an image payload differs from APE's cache file, level by level.

static class Diff
{
    public static void Run(string ape, string payload)
    {
        var a = Apex.Render.Data.IO.Lz4Container.ReadFile(ape);
        var b = File.ReadAllBytes(payload);
        Console.WriteLine($"sizes {a.Length} {b.Length}; header ape {BitConverter.ToUInt32(a, 0)}/{BitConverter.ToUInt32(a, 4)}/{BitConverter.ToUInt32(a, 8)} ours {BitConverter.ToUInt32(b, 0)}/{BitConverter.ToUInt32(b, 4)}/{BitConverter.ToUInt32(b, 8)}");
        int p = 12, n = (int)BitConverter.ToUInt32(a, 8);
        for (int l = 0; l < n && p + 12 <= Math.Min(a.Length, b.Length); l++)
        {
            int w = BitConverter.ToInt32(a, p), h = BitConverter.ToInt32(a, p + 4), bpp = BitConverter.ToInt32(a, p + 8);
            int size = w * h * bpp / 8;
            p += 12;
            int diffs = 0, first = -1;
            for (int i = 0; i < size && p + i < Math.Min(a.Length, b.Length); i++)
                if (a[p + i] != b[p + i]) { diffs++; if (first < 0) first = i; }
            Console.WriteLine($"level {l} {w}x{h} bpp {bpp}: {diffs} bytes differ, first at {first} (block {(first < 0 ? -1 : first / 16)})");
            if (first >= 0)
            {
                int blk = first / 16 * 16;
                Console.WriteLine("  ape  " + System.Convert.ToHexString(a, p + blk, 16));
                Console.WriteLine("  ours " + System.Convert.ToHexString(b, p + blk, 16));
            }
            p += size;
        }
    }
}
