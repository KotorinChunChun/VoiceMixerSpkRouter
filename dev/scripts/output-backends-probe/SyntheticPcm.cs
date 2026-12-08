using System.Runtime.InteropServices;
using NAudio.Wave;

/// <summary>実音声に触れず、指定されたフレーム数の確認に使うステレオ信号。</summary>
internal sealed class SyntheticPcm : IWaveProvider
{
    private readonly float[] signal;
    private int framesRead;

    public SyntheticPcm(int rate, bool tone)
    {
        WaveFormat = WaveFormat.CreateIeeeFloatWaveFormat(rate, 2);
        TestFrames = rate / 2;
        signal = new float[TestFrames * 2];
        if (!tone)
            return;

        for (int frame = 0; frame < TestFrames; frame++)
        {
            int segment = frame % (TestFrames / 2);
            double fade = Math.Min(1.0, Math.Min(segment, TestFrames / 2 - segment) / (rate * 0.015));
            float value = (float)(0.025 * fade * Math.Sin(2 * Math.PI * 440 * frame / rate));
            int channel = frame < TestFrames / 2 ? 0 : 1;
            signal[frame * 2 + channel] = value;
        }
    }

    public WaveFormat WaveFormat { get; }
    public int TestFrames { get; }
    public int FramesRead => Volatile.Read(ref framesRead);

    public int Read(byte[] buffer, int offset, int count) => Read(buffer.AsSpan(offset, count));

    public int Read(Span<byte> buffer)
    {
        Fill(MemoryMarshal.Cast<byte, float>(buffer));
        return buffer.Length;
    }

    public void Fill(Span<float> output)
    {
        output.Clear();
        int offset = FramesRead * 2;
        int count = Math.Min(output.Length & ~1, Math.Max(0, signal.Length - offset));
        signal.AsSpan(offset, count).CopyTo(output);
        Volatile.Write(ref framesRead, offset / 2 + count / 2);
    }
}
