using System.Diagnostics;
using System.Globalization;
using System.Text.Json;
using NAudio.CoreAudioApi;
using NAudio.Wave;

internal static class Program
{
    [STAThread]
    private static int Main(string[] args)
    {
        try
        {
            var options = Options.Parse(args);
            if (options.Stream)
            {
                StreamingOutput.Run(options);
                return 0;
            }
            var result = options.List
                ? ListOutputs(options)
                : Probe(options);
            Console.WriteLine(JsonSerializer.Serialize(result));
            return 0;
        }
        catch (Exception error)
        {
            Console.WriteLine(JsonSerializer.Serialize(new
            {
                ok = false,
                error = error is UsageException ? "invalid_arguments" : "output_probe_failed",
                detail = error.Message
            }));
            return 1;
        }
    }

    private static object ListOutputs(Options options)
    {
        using var enumerator = new MMDeviceEnumerator();
        var endpoints = new List<object>();
        foreach (var endpoint in enumerator.EnumerateAudioEndPoints(DataFlow.Render, DeviceState.Active))
        {
            using (endpoint)
                endpoints.Add(new { id = endpoint.ID, name = endpoint.FriendlyName });
        }
        var asio = AsioDevice.GetDriverNames();
        object wdm = new { available = false, reason = "portaudio_path_required" };
        if (options.PortAudioPath != null)
        {
            try
            {
                using var port = new PortAudioWdm(options.PortAudioPath);
                wdm = new { available = port.IsAvailable, devices = port.List() };
            }
            catch (Exception error)
            {
                wdm = new { available = false, reason = error.Message };
            }
        }
        return new { ok = true, wasapi = endpoints, asio, wdmKs = wdm };
    }

    private static object Probe(Options options)
    {
        return options.Backend switch
        {
            "asio" => ProbeAsio(options),
            "wasapi" or "wasapi-low" or "wasapi-exclusive" => ProbeWasapi(options),
            "wdm-ks" => ProbeWdm(options),
            _ => throw new UsageException("出力方式を指定してください。")
        };
    }

    private static object ProbeAsio(Options options)
    {
        if (!AsioDevice.GetDriverNames().Contains(options.Device, StringComparer.Ordinal))
            throw new InvalidOperationException("指定されたASIOドライバーが登録されていません。");
        using var driver = AsioDevice.Open(options.Device);
        int[] channels = [options.Left, options.Right];
        if (channels.Any(channel => channel >= driver.Capabilities.NbOutputChannels))
            throw new InvalidOperationException("指定されたASIO出力チャンネルが存在しません。");
        int rate = options.SampleRate ?? (int)driver.CurrentSampleRate;
        if (rate is < 8_000 or > 192_000 || !driver.IsSampleRateSupported(rate))
            throw new InvalidOperationException("指定されたサンプルレートを機器がサポートしていません。");

        var source = new SyntheticPcm(rate, options.Tone);
        driver.InitPlayback(new AsioPlaybackOptions
        {
            Source = source,
            OutputChannels = channels
        });
        driver.Start();
        try
        {
            WaitForFrames(source);
        }
        finally
        {
            driver.Stop();
        }
        return new
        {
            ok = true,
            backend = "asio",
            device = options.Device,
            channels = channels.Select(channel => channel + 1),
            sampleRate = rate,
            driverLatencyFrames = driver.OutputLatencySamples,
            processedFrames = source.FramesRead,
            audible = options.Tone
        };
    }

    private static object ProbeWasapi(Options options)
    {
        using var enumerator = new MMDeviceEnumerator();
        using var endpoint = enumerator.GetDevice(options.Device);
        var builder = new WasapiPlayerBuilder().WithDevice(endpoint);
        if (options.Backend == "wasapi-low")
            builder.WithLowLatency(required: true);
        if (options.Backend == "wasapi-exclusive")
            builder.WithExclusiveMode();

        using var player = builder.Build();
        int rate = options.SampleRate ?? 48_000;
        var source = new SyntheticPcm(rate, options.Tone);
        player.Init(source);
        player.Play();
        try
        {
            WaitForFrames(source);
        }
        finally
        {
            player.Stop();
        }
        return new
        {
            ok = true,
            backend = options.Backend,
            device = endpoint.ID,
            name = endpoint.FriendlyName,
            lowLatencyActive = player.LowLatencyActive,
            sampleRate = rate,
            processedFrames = source.FramesRead,
            audible = options.Tone
        };
    }

    private static object ProbeWdm(Options options)
    {
        using var port = new PortAudioWdm(options.PortAudioPath
            ?? throw new UsageException("WDM-KSには --portaudio <DLLの絶対パス> が必要です。"));
        int index = int.Parse(options.Device, CultureInfo.InvariantCulture);
        int rate = options.SampleRate ?? port.DefaultSampleRate(index);
        int processed = port.Probe(index, new SyntheticPcm(rate, options.Tone));
        return new
        {
            ok = true,
            backend = "wdm-ks",
            device = options.Device,
            sampleRate = rate,
            processedFrames = processed,
            audible = options.Tone
        };
    }

    private static void WaitForFrames(SyntheticPcm source)
    {
        var clock = Stopwatch.StartNew();
        while (source.FramesRead < source.TestFrames && clock.Elapsed < TimeSpan.FromSeconds(4))
            Thread.Sleep(10);
        if (source.FramesRead < source.TestFrames)
            throw new TimeoutException("出力処理から音声フレームが要求されませんでした。");
        // 最終フレームのあとに短い無音を渡し、途中で試聴音を切らない。
        Thread.Sleep(150);
    }
}

internal sealed class UsageException(string message) : Exception(message);

internal sealed record Options(bool List, bool Stream, string Backend, string Device, int? SampleRate,
    int Left, int Right, bool Tone, string? PortAudioPath)
{
    public static Options Parse(string[] args)
    {
        if (args.Length == 0 || args[0] is not ("list" or "probe" or "stream"))
            throw new UsageException("list [--portaudio <DLL>] または probe <方式> <ID> [--rate <Hz>] [--channels <左> <右>] [--tone] [--portaudio <DLL>] を指定してください。");
        bool list = args[0] == "list";
        if (!list && (args.Length < 3 || string.IsNullOrWhiteSpace(args[2])))
            throw new UsageException("probeには、方式とlistで取得した出力先IDが必要です。");

        bool stream = args[0] == "stream";
        string backend = list ? "" : args[1];
        string device = list ? "" : args[2];
        int? rate = null;
        int left = 0;
        int right = 1;
        bool tone = false;
        string? path = null;
        for (int i = list ? 1 : 3; i < args.Length; i++)
        {
            switch (args[i])
            {
                case "--portaudio" when i + 1 < args.Length:
                    path = args[++i];
                    if (!Path.IsPathFullyQualified(path))
                        throw new UsageException("PortAudio DLLは絶対パスで指定してください。");
                    break;
                case "--rate" when !list && i + 1 < args.Length:
                    if (!int.TryParse(args[++i], out int parsedRate) || parsedRate is < 8_000 or > 192_000)
                        throw new UsageException("サンプルレートは8000〜192000 Hzで指定してください。");
                    rate = parsedRate;
                    break;
                case "--channels" when backend == "asio" && i + 2 < args.Length:
                    if (!int.TryParse(args[++i], out left) || !int.TryParse(args[++i], out right)
                        || left < 1 || right < 1 || left == right)
                        throw new UsageException("左右のASIOチャンネルを1からの異なる番号で指定してください。");
                    left--;
                    right--;
                    break;
                case "--tone" when !list:
                    tone = true;
                    break;
                default:
                    throw new UsageException($"不明または値のない引数: {args[i]}");
            }
        }

        if (backend == "wdm-ks" && !stream && (!int.TryParse(device, out int index) || index < 0))
            throw new UsageException("WDM-KSの出力先はlistで取得した番号で指定してください。");
        return new Options(list, stream, backend, device, rate, left, right, tone, path);
    }
}
