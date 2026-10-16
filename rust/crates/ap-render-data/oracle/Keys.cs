// `keys` mode: golden values of the cache key recipes (CacheKeys, Md4, CacheHash) for ap-render-data's unit tests.

using Apex.Render.Data.Hashing;
using Apex.Render.Data.Shaders;

static class Keys
{
    public static void Run()
    {
        var ascii = System.Text.Encoding.ASCII;
        Console.WriteLine($"md4(abc)\t{Md4.Hash(ascii.GetBytes("abc")).ToDigestHex()}");
        Console.WriteLine($"md4(long)\t{Md4.Hash(ascii.GetBytes(new string('x', 1000))).ToDigestHex()}");
        var seeded = Md4.Seeded(ascii.GetBytes("USE_GPU_SKIN"));
        Console.WriteLine($"seeded\t{seeded.ToFileName()}");
        Console.WriteLine($"chain\t{Md4.Chain(seeded, ascii.GetBytes("1")).ToFileName()}");
        Console.WriteLine($"define0\t{CacheKeys.DefineKey([]).ToFileName()}");
        Console.WriteLine($"define2\t{CacheKeys.DefineKey([new ShaderDefine("USE_GPU_SKIN", "1"), new ShaderDefine("USE_SIEGE_SKINNING", "0")]).ToFileName()}");
        var sig = Md4.Seeded(ascii.GetBytes("file bytes"));
        Console.WriteLine($"sig\t{sig.ToFileName()}");
        Console.WriteLine($"xmesh\t{CacheKeys.XMeshHash(sig, XModelLodParameters.Default).ToFileName()}");
        Console.WriteLine($"xmesh_scaled\t{CacheKeys.XMeshHash(sig, XModelLodParameters.Default with { Scale = 2.54f }).ToFileName()}");
        Console.WriteLine($"xmesh_auto\t{CacheKeys.XMeshHash(sig, XModelLodParameters.Default, @"model_export\a\b_lod0.xmodel_bin", seeded).ToFileName()}");
        Console.WriteLine($"xmesh_hybrid\t{CacheKeys.XMeshHash(sig, XModelLodParameters.Default, "x.xmodel_bin", seeded, new AutoLodAlgo("hybrid-1")).ToFileName()}");
        Console.WriteLine($"xanim\t{CacheKeys.XAnimHash(sig, "delta", true, false, "j_spine4").ToFileName()}");
        Console.WriteLine($"xanim_plain\t{CacheKeys.XAnimHash(sig, "absolute", false, true, "").ToFileName()}");
    }
}
