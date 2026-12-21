using NAudio.Wave;
using NAudio.Wave.SampleProviders;

namespace VoxPerch;

// SAPI pulls 16-bit PCM. WASAPI pushes endpoint packets, and stops delivering packets
// entirely while the output is silent. Keep a real-time clock so silence can end a phrase.
internal sealed class LoopbackStream : Stream
{
    public const int Rate = 16000;
    private const int FrameMs = 20;
    private readonly byte[] frame = new byte[Rate * FrameMs / 1000 * sizeof(short)];
    private readonly BufferedWaveProvider input;
    private readonly SampleToWaveProvider16 pcm;
    private readonly object timer = new();
    private long nextFrame;
    private int available;
    private long position;
    private volatile bool complete;

    public LoopbackStream(WaveFormat format)
    {
        input = new BufferedWaveProvider(format.AsStandardWaveFormat()) {
            BufferDuration = TimeSpan.FromSeconds(2), ReadFully = true, DiscardOnBufferOverflow = true
        };
        ISampleProvider samples = input.ToSampleProvider();
        if (samples.WaveFormat.Channels > 1) samples = new Mono(samples);
        if (samples.WaveFormat.SampleRate != Rate) samples = new WdlResamplingSampleProvider(samples, Rate);
        pcm = new SampleToWaveProvider16(samples);
    }

    public void Push(byte[] buffer, int count)
    {
        if (complete || count <= 0) return;
        // Drop stale audio rather than replaying a growing backlog after suspend/resume.
        if (input.BufferedDuration.TotalMilliseconds > 950) input.ClearBuffer();
        input.AddSamples(buffer, 0, count);
    }

    public void Complete()
    {
        lock (timer) {
            complete = true;
            Monitor.PulseAll(timer);
        }
    }

    private bool NextFrame()
    {
        lock (timer) {
            long now = Environment.TickCount64;
            if (nextFrame == 0 || now - nextFrame > 500) nextFrame = now + 120;
            while (!complete && (now = Environment.TickCount64) < nextFrame)
                Monitor.Wait(timer, (int)(nextFrame - now));
            if (complete) return false;
            nextFrame += FrameMs;
        }
        int bytes = pcm.Read(frame, 0, frame.Length);
        if (bytes < frame.Length) Array.Clear(frame, bytes, frame.Length - bytes);
        available = frame.Length;
        return true;
    }

    public override int Read(byte[] buffer, int offset, int count)
    {
        ValidateBufferArguments(buffer, offset, count);
        int read = 0;
        while (read < count && !complete) {
            if (available == 0 && !NextFrame()) break;
            int n = Math.Min(available, count - read);
            Buffer.BlockCopy(frame, frame.Length - available, buffer, offset + read, n);
            available -= n;
            position += n;
            read += n;
        }
        return read;
    }

    protected override void Dispose(bool disposing)
    {
        if (disposing) Complete();
        base.Dispose(disposing);
    }

    // System.Speech's COM adapter queries Length and Position even on a live stream.
    public override long Length => long.MaxValue;
    public override long Position { get => position; set => Seek(value, SeekOrigin.Begin); }
    public override long Seek(long offset, SeekOrigin origin)
    {
        if (origin == SeekOrigin.Current && offset == 0 || origin == SeekOrigin.Begin && offset == position)
            return position;
        throw new NotSupportedException();
    }
    public override bool CanRead => true;
    public override bool CanWrite => false;
    public override bool CanSeek => false;
    public override void Flush() { }
    public override void SetLength(long value) => throw new NotSupportedException();
    public override void Write(byte[] buffer, int offset, int count) => throw new NotSupportedException();

    private sealed class Mono(ISampleProvider source) : ISampleProvider
    {
        private float[] scratch = [];
        public WaveFormat WaveFormat { get; } = WaveFormat.CreateIeeeFloatWaveFormat(source.WaveFormat.SampleRate, 1);
        public int Read(float[] buffer, int offset, int count)
        {
            int channels = source.WaveFormat.Channels;
            int needed = checked(count * channels);
            if (scratch.Length < needed) scratch = new float[needed];
            int frames = source.Read(scratch, 0, needed) / channels;
            for (int i = 0; i < frames; i++) {
                float total = 0f;
                for (int c = 0; c < channels; c++) total += scratch[i * channels + c];
                buffer[offset + i] = total / channels;
            }
            return frames;
        }
    }
}
