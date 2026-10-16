// The C# oracle for ap-audio's notetrack trigger rules (AP-SND-01, AP-SND-02): drives Apex's own NotetrackTimeline
// with generated sequences of frame moves and writes, per step, which markers sounded.
//
//   dotnet run --project rust/crates/ap-audio/oracle -- <out>      (build Apex.Editor first)
//
// The goldens in tests/golden are its output. Every case lists its markers and steps, so the Rust test replays the
// same input and compares what played; nothing in the file depends on a random generator the port would need to match.

using System.Globalization;
using System.Reflection;
using System.Text;
using Apex.Editor.Services.Preview.Notetracks;
using Apex.Editor.ViewModels;

var bin = Path.GetFullPath(Path.Combine(Path.GetDirectoryName(Src())!, "..", "..", "..", "..", "Apex.Editor", "bin", "Debug", "net10.0"));
AppDomain.CurrentDomain.AssemblyResolve += (_, e) =>
{
    var path = Path.Combine(bin, new AssemblyName(e.Name).Name + ".dll");
    return File.Exists(path) ? Assembly.LoadFrom(path) : null;
};
Run(args[0]);

static string Src([System.Runtime.CompilerServices.CallerFilePath] string path = "") => path;
static string D(double d) => d.ToString("R", CultureInfo.InvariantCulture);

static void Run(string output)
{
    var rng = new Random(20261016);
    var sb = new StringBuilder();
    for (var c = 0; c < 400; c++)
    {
        var last = rng.Next(0, 3) == 0 ? rng.Next(0, 3) : rng.Next(5, 40);
        var count = rng.Next(0, 9);
        var markers = new List<NotetrackMarker>();
        var lines = new List<string>();
        for (var i = 0; i < count; i++)
        {
            var frame = rng.Next(0, last + 1);
            var source = rng.Next(3) == 0 ? NotetrackSource.Export : NotetrackSource.Gdt;
            var kind = rng.Next(5);   // 0 silent sound, 1 not a sound, else playable
            var label = "m" + i;
            var state = kind == 0 ? NotetrackSoundState.UnknownAlias : kind == 1 ? NotetrackSoundState.None : NotetrackSoundState.Playable;
            markers.Add(new NotetrackMarker(frame, label, source)
            {
                SoundState = state,
                Variants = state == NotetrackSoundState.Playable ? new[] { new SoundVariant("p/" + label + ".wav", 1f, 1f) } : Array.Empty<SoundVariant>(),
            });
            lines.Add($"marker\t{label}\t{frame}\t{(source == NotetrackSource.Export ? "E" : "G")}\t{(state == NotetrackSoundState.Playable ? "P" : state == NotetrackSoundState.None ? "N" : "S")}");
        }
        var start = rng.Next(0, 3) == 0 ? 0 : rng.Next(0, last + 1);
        var played = new List<string>();
        var timeline = new NotetrackTimeline(() => new Fake(), new Random(1));
        timeline.SoundStarted += (m, _, _) => played.Add(m.Label);
        timeline.Load(markers, last, null, start).GetAwaiter().GetResult();
        sb.Append($"case\t{c}\t{last}\t{start}\n");
        foreach (var l in lines) sb.Append(l).Append('\n');
        var frame2 = (double)start;
        var steps = rng.Next(5, 30);
        for (var s = 0; s < steps; s++)
        {
            played.Clear();
            string line;
            switch (rng.Next(9))
            {
                case 0: { var f = rng.Next(0, 3) == 0 ? 0.0 : rng.Next(0, last + 1); timeline.PlaybackStarted(f); frame2 = f; line = $"start\t{D(f)}"; break; }
                case 1: case 2: { // the clock: forward by a fraction, wrapping at the end
                    var step = rng.Next(1, 9) * 0.25;
                    var f = frame2 + step; if (f > last) f -= last + 1;
                    if (f < 0) f = 0;
                    timeline.FrameChanged(f, true); frame2 = f; line = $"frame\t{D(f)}\t1"; break; }
                case 3: { var f = Math.Clamp(frame2 + (rng.Next(2) == 0 ? 1 : -1), 0, last); timeline.FrameChanged(f, false); frame2 = f; line = $"frame\t{D(f)}\t0"; break; }
                case 4: { var f = (double)rng.Next(0, last + 1); timeline.FrameChanged(f, false); frame2 = f; line = $"frame\t{D(f)}\t0"; break; }
                case 5: { var f = Math.Clamp(frame2 + rng.Next(-6, 7) * 0.5, 0, last); timeline.FrameChanged(f, false); frame2 = f; line = $"frame\t{D(f)}\t0"; break; }
                case 6: { var on = rng.Next(2) == 0; timeline.IsScrubbing = on; line = $"scrub\t{(on ? 1 : 0)}"; break; }
                case 7: { timeline.ScrubPressed(); line = "press"; break; }
                default: { timeline.Reload(markers, null).GetAwaiter().GetResult(); line = "reload"; break; }
            }
            sb.Append("step\t").Append(line).Append("\t=>\t").Append(string.Join(",", played)).Append('\n');
        }
    }
    File.WriteAllText(output, sb.ToString());
}

sealed class Fake : INotetrackAudio
{
    public event Action<string>? Undecodable { add { } remove { } }
    public void Play(string path, float volume) { }
    public void StopAll() { }
    public void Dispose() { }
}
