// `crt` mode: does the CRT Rust links (ucrtbase.dll on x86_64-pc-windows-msvc) give the same bits as msvcr110.dll, the
// CRT APE imports its acosf/powf/log/exp from? If it does everywhere the converters reach, ap-render-data can use std's
// functions and still match APE bit for bit, with no FFI.

using System.Runtime.InteropServices;

static unsafe class CrtCheck
{
    public static void Run(string output)
    {
        var a = NativeLibrary.Load("msvcr110.dll");
        var b = NativeLibrary.Load("ucrtbase.dll");
        var report = new System.Text.StringBuilder();

        var acosA = (delegate* unmanaged[Cdecl]<float, float>)NativeLibrary.GetExport(a, "acosf");
        var acosB = (delegate* unmanaged[Cdecl]<float, float>)NativeLibrary.GetExport(b, "acosf");
        var powfA = (delegate* unmanaged[Cdecl]<float, float, float>)NativeLibrary.GetExport(a, "powf");
        var powfB = (delegate* unmanaged[Cdecl]<float, float, float>)NativeLibrary.GetExport(b, "powf");
        var logA = (delegate* unmanaged[Cdecl]<double, double>)NativeLibrary.GetExport(a, "log");
        var logB = (delegate* unmanaged[Cdecl]<double, double>)NativeLibrary.GetExport(b, "log");
        var expA = (delegate* unmanaged[Cdecl]<double, double>)NativeLibrary.GetExport(a, "exp");
        var expB = (delegate* unmanaged[Cdecl]<double, double>)NativeLibrary.GetExport(b, "exp");

        nint pa = (nint)acosA, pb = (nint)acosB;
        // acosf over every float in [-1, 1] (both signs: bit patterns 0..0x3F800000 with and without the sign bit).
        Sweep(report, "acosf", 0x3F800000u, x =>
        {
            float r1 = ((delegate* unmanaged[Cdecl]<float, float>)pa)(x), r2 = ((delegate* unmanaged[Cdecl]<float, float>)pb)(x);
            return (BitConverter.SingleToUInt32Bits(r1), BitConverter.SingleToUInt32Bits(r2));
        }, bothSigns: true);

        nint qa = (nint)powfA, qb = (nint)powfB;
        foreach (uint ybits in new uint[] { 0x4019999A, 0x3ED55555 })
        {
            float y = BitConverter.UInt32BitsToSingle(ybits);
            // Every non-negative float up to 64 (0x42800000): sRGB inputs, HDR float sources included.
            Sweep(report, $"powf(x, {y:R})", 0x42800000u, x =>
            {
                float r1 = ((delegate* unmanaged[Cdecl]<float, float, float>)qa)(x, y), r2 = ((delegate* unmanaged[Cdecl]<float, float, float>)qb)(x, y);
                return (BitConverter.SingleToUInt32Bits(r1), BitConverter.SingleToUInt32Bits(r2));
            }, bothSigns: false);
        }

        // log over the triangle areas the xmesh converter feeds it (floats >= 1e-4, widened to double): every float.
        nint la = (nint)logA, lb = (nint)logB;
        Sweep(report, "log((double)f), f >= 1e-4", 0x7F800000u, x =>
        {
            if (!(x >= 0.000099999997f)) return (0ul, 0ul);
            double r1 = ((delegate* unmanaged[Cdecl]<double, double>)la)(x), r2 = ((delegate* unmanaged[Cdecl]<double, double>)lb)(x);
            return (BitConverter.DoubleToUInt64Bits(r1), BitConverter.DoubleToUInt64Bits(r2));
        }, bothSigns: false);

        // exp of a mean of logs: random doubles in [-12, 30].
        nint ea = (nint)expA, eb = (nint)expB;
        long expDiff = 0, expN = 200_000_000;
        string expFirst = "";
        Parallel.For(0, 64, part =>
        {
            var rng = new Random(1234 + part);
            long local = 0;
            for (long i = 0; i < expN / 64; i++)
            {
                double x = -12.0 + 42.0 * rng.NextDouble();
                double r1 = ((delegate* unmanaged[Cdecl]<double, double>)ea)(x), r2 = ((delegate* unmanaged[Cdecl]<double, double>)eb)(x);
                if (BitConverter.DoubleToUInt64Bits(r1) != BitConverter.DoubleToUInt64Bits(r2))
                {
                    local++;
                    lock (report) if (expFirst.Length == 0) expFirst = $"{x:R} -> {r1:R} vs {r2:R}";
                }
            }
            Interlocked.Add(ref expDiff, local);
        });
        report.Append($"exp(random in [-12,30]): {expN} samples, {expDiff} differ {expFirst}\n");

        File.WriteAllText(output, report.ToString());
        Console.Write(report);
    }

    private static void Sweep<T>(System.Text.StringBuilder report, string name, uint maxBits, Func<float, (T, T)> f, bool bothSigns)
        where T : IEquatable<T>
    {
        long diff = 0, total = 0;
        var examples = new List<string>();
        const uint chunk = 1u << 22;
        uint chunks = maxBits / chunk + 1;
        Parallel.For(0, (int)chunks * (bothSigns ? 2 : 1), c =>
        {
            uint sign = c >= chunks ? 0x80000000u : 0u;
            uint lo = (uint)(c % chunks) * chunk, hi = Math.Min(maxBits, lo + chunk - 1);
            long localDiff = 0, localTotal = 0;
            for (uint bits = lo; bits <= hi && bits >= lo; bits++)
            {
                float x = BitConverter.UInt32BitsToSingle(bits | sign);
                var (r1, r2) = f(x);
                localTotal++;
                if (!r1.Equals(r2))
                {
                    localDiff++;
                    lock (examples) if (examples.Count < 8) examples.Add($"{x:R} (0x{bits | sign:X8}): {r1} vs {r2}");
                }
            }
            Interlocked.Add(ref diff, localDiff);
            Interlocked.Add(ref total, localTotal);
        });
        report.Append($"{name}: {total} inputs, {diff} differ\n");
        foreach (var e in examples)
            report.Append($"  {e}\n");
    }
}
