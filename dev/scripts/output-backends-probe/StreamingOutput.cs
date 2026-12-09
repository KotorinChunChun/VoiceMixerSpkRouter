using System.Collections.Concurrent;
using System.Runtime.InteropServices;
using System.Text.Json;
using NAudio.CoreAudioApi;
using NAudio.Wave;
using NAudio.Wave.SampleProviders;

internal static class StreamingOutput
{
    public static void Run(Options options)
    {
        using var input = Console.OpenStandardInput();
        var pcm = new PipePcm();
        var reader = Task.Run(() => ReadChunks(input, pcm));
        switch (options.Backend)
        {
            case "asio":
                Asio(options, pcm, reader);
                break;
            case "wasapi-low":
            case "wasapi-exclusive":
                Wasapi(options, pcm, reader);
                break;
            case "wdm-ks":
                Wdm(options, pcm, reader);
                break;
            default:
                throw new UsageException("ストリーム出力方式が不正です。");
        }
    }

    private static void Wasapi(Options options, IWaveProvider pcm, Task reader)
    {
        using var enumerator = new MMDeviceEnumerator();
        using var endpoint = enumerator.GetDevice(options.Device);
        var builder = new WasapiPlayerBuilder().WithDevice(endpoint);
        if (options.Backend == "wasapi-low")
            builder.WithLowLatency(required: true);
        else
            builder.WithExclusiveMode();

        using var player = builder.Build();
        player.Init(pcm);
        var stopped = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        player.PlaybackStopped += (_, args) =>
        {
            if (args.Exception is { } error)
                stopped.TrySetException(error);
            else
                stopped.TrySetResult();
        };
        player.Play();
        Ready();
        try
        {
            WaitForInputOrDevice(reader, stopped.Task);
        }
        finally { player.Stop(); }
    }

    private static void Asio(Options options, IWaveProvider pcm, Task reader)
    {
        if (!AsioDevice.GetDriverNames().Contains(options.Device, StringComparer.Ordinal))
            throw new InvalidOperationException("指定されたASIOドライバーが登録されていません。");
        using var driver = AsioDevice.Open(options.Device);
        int[] channels = [options.Left, options.Right];
        if (channels.Any(channel => channel >= driver.Capabilities.NbOutputChannels))
            throw new InvalidOperationException("指定されたASIO出力チャンネルが存在しません。");
        int rate = (int)driver.CurrentSampleRate;
        if (rate <= 0 || !driver.IsSampleRateSupported(rate))
            throw new InvalidOperationException("ASIO機器の現在のサンプルレートを使用できません。");

        driver.InitPlayback(new AsioPlaybackOptions
        {
            Source = AtRate(pcm, rate),
            OutputChannels = channels
        });
        var stopped = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        driver.DriverResetRequest += (_, _) => stopped.TrySetResult();
        driver.Start();
        Ready();
        try { WaitForInputOrDevice(reader, stopped.Task); }
        finally { driver.Stop(); }
    }

    private static void Wdm(Options options, IWaveProvider pcm, Task reader)
    {
        using var port = new PortAudioWdm(options.PortAudioPath
            ?? throw new UsageException("WDM-KS用のPortAudioがありません。"));
        int index = port.FindOutput(options.Device);
        int rate = port.DefaultSampleRate(index);
        var source = AtRate(pcm, rate);
        var scratch = new byte[Math.Max(65_536, rate / 2) * 8];
        port.Stream(index, rate, output =>
        {
            var bytes = MemoryMarshal.AsBytes(output);
            if (bytes.Length > scratch.Length)
            {
                output.Clear();
                return false;
            }
            var buffer = scratch.AsSpan(0, bytes.Length);
            buffer.Clear();
            source.Read(buffer);
            buffer.CopyTo(bytes);
            return true;
        }, reader, Ready);
    }

    private static IWaveProvider AtRate(IWaveProvider pcm, int rate) =>
        pcm.WaveFormat.SampleRate == rate
            ? pcm
            : new WdlResamplingSampleProvider(pcm.ToSampleProvider(), rate).ToWaveProvider();

    private static void WaitForInputOrDevice(Task reader, Task stopped)
    {
        Task winner = Task.WhenAny(reader, stopped).GetAwaiter().GetResult();
        winner.GetAwaiter().GetResult();
        if (winner == stopped && !reader.IsCompleted)
            throw new InvalidOperationException("音声機器の再生が停止しました。");
    }

    private static void Ready()
    {
        Console.WriteLine(JsonSerializer.Serialize(new { ok = true }));
        Console.Out.Flush();
    }

    private static void ReadChunks(Stream input, PipePcm pcm)
    {
        var block = new byte[480 * 2 * sizeof(float)];
        for (;;)
        {
            int length = 0;
            while (length < block.Length)
            {
                int received = input.Read(block.AsSpan(length));
                if (received == 0)
                {
                    if (length != 0)
                        throw new EndOfStreamException("音声ブロックの途中で入力が終了しました。");
                    return;
                }
                length += received;
            }
            pcm.Enqueue((byte[])block.Clone());
        }
    }

    private sealed class PipePcm : IWaveProvider
    {
        private readonly ConcurrentQueue<byte[]> queue = new();
        private byte[]? current;
        private int offset;

        public WaveFormat WaveFormat { get; } = WaveFormat.CreateIeeeFloatWaveFormat(48_000, 2);

        public void Enqueue(byte[] block)
        {
            while (queue.Count >= 5 && queue.TryDequeue(out _)) { }
            queue.Enqueue(block);
        }

        public int Read(byte[] output, int offset, int count) => Read(output.AsSpan(offset, count));

        public int Read(Span<byte> output)
        {
            int count = output.Length;
            while (!output.IsEmpty)
            {
                if (current == null && !queue.TryDequeue(out current))
                {
                    output.Clear();
                    break;
                }
                int take = Math.Min(output.Length, current!.Length - offset);
                current.AsSpan(offset, take).CopyTo(output);
                output = output[take..];
                offset += take;
                if (offset == current.Length)
                {
                    current = null;
                    offset = 0;
                }
            }
            return count;
        }
    }
}
