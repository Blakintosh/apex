// `crt-digests` mode: msvcr110's own outputs, digested per chunk of 2^16 inputs, so ap-render-data's transcription
// (conversion/crt_math.rs) can be checked against every input the converters can feed it without shipping the values:
//
//   acosf.bin      acosf over all 2^32 bit patterns
//   powf_2_4.bin   powf(x, 2.4f) over every x in [0, +inf] (bits 0..0x7F800000)
//   powf_1_2_4.bin powf(x, 1/2.4f) over the same x
//   log.bin        log((double)x) over every normal positive float x and +inf (bits 0x00800000..0x7F800000)
//   exp.bin        exp over 2^28 doubles in [-12, 30] from splitmix64 (seed 0x5EED)
//
// Each file is u64 digests, one per chunk: FNV-1a 64 folding each result's bits as one word.

using System.Runtime.InteropServices;

static unsafe class CrtDigests
{
    public const int ChunkBits = 16;

    public static void Run(string outDir)
    {
        Directory.CreateDirectory(outDir);
        var h = NativeLibrary.Load("msvcr110.dll");
        nint acos = NativeLibrary.GetExport(h, "acosf"), powf = NativeLibrary.GetExport(h, "powf");
        nint log = NativeLibrary.GetExport(h, "log"), exp = NativeLibrary.GetExport(h, "exp");
        Write(outDir, "acosf.bin", 0, 0x1_0000_0000, b => BitConverter.SingleToUInt32Bits(((delegate* unmanaged[Cdecl]<float, float>)acos)(BitConverter.UInt32BitsToSingle((uint)b))));
        float y1 = BitConverter.UInt32BitsToSingle(0x4019999A), y2 = BitConverter.UInt32BitsToSingle(0x3ED55555);
        Write(outDir, "powf_2_4.bin", 0, 0x7F80_0001, b => BitConverter.SingleToUInt32Bits(((delegate* unmanaged[Cdecl]<float, float, float>)powf)(BitConverter.UInt32BitsToSingle((uint)b), y1)));
        Write(outDir, "powf_1_2_4.bin", 0, 0x7F80_0001, b => BitConverter.SingleToUInt32Bits(((delegate* unmanaged[Cdecl]<float, float, float>)powf)(BitConverter.UInt32BitsToSingle((uint)b), y2)));
        Write(outDir, "log.bin", 0x0080_0000, 0x7F80_0001, b => BitConverter.DoubleToUInt64Bits(((delegate* unmanaged[Cdecl]<double, double>)log)(BitConverter.UInt32BitsToSingle((uint)b))));
        Write(outDir, "exp.bin", 0, 1L << 28, i => BitConverter.DoubleToUInt64Bits(((delegate* unmanaged[Cdecl]<double, double>)exp)(ExpInput(i))));
    }

    /// The i-th exp input: splitmix64(0x5EED + i) mapped to [-12, 30).
    public static double ExpInput(long i)
    {
        ulong z = 0x5EEDul + (ulong)i * 0x9E3779B97F4A7C15ul;
        z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ul;
        z = (z ^ (z >> 27)) * 0x94D049BB133111EBul;
        z ^= z >> 31;
        return -12.0 + 42.0 * ((z >> 11) * (1.0 / (1ul << 53)));
    }

    private static void Write(string dir, string name, long from, long to, Func<long, ulong> f)
    {
        long chunks = (to - from + (1L << ChunkBits) - 1) >> ChunkBits;
        var digests = new ulong[chunks];
        Parallel.For(0, chunks, c =>
        {
            ulong d = 0xcbf29ce484222325ul;
            long lo = from + (c << ChunkBits), hi = Math.Min(to, lo + (1L << ChunkBits));
            for (long i = lo; i < hi; i++)
                d = (d ^ f(i)) * 0x100000001b3ul;
            digests[c] = d;
        });
        File.WriteAllBytes(Path.Combine(dir, name), MemoryMarshal.AsBytes(digests.AsSpan()).ToArray());
        Console.WriteLine($"{name}: {chunks} chunks");
    }
}
