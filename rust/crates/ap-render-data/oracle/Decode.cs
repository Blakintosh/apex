// `decode <BO3> <image> <out>` mode: the source exactly as APE's converter decodes it (WIC or the install's OpenEXR):
// i32 width, i32 height, then width x height x 4 floats.

static class Decode
{
    public static void Run(string bo3, string image, string output)
    {
        var img = Apex.Render.Data.Conversion.Images.SourceImageLoader.Load(Apex.Render.Data.ToolsGfxInstall.FromRoot(bo3), image);
        using var w = new BinaryWriter(File.Create(output));
        w.Write(img.Width);
        w.Write(img.Height);
        foreach (var f in img.Data) w.Write(f);
    }
}
