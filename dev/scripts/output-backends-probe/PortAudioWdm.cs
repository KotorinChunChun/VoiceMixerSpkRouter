using System.Diagnostics;
using System.Runtime.InteropServices;

internal sealed class PortAudioWdm : IDisposable
{
    private const int WdmKs = 11;
    private const uint Float32 = 1;
    private readonly nint library;
    private readonly GetInt terminate;
    private readonly GetInt deviceCount;
    private readonly GetInfo deviceInfo;
    private readonly GetInfo hostInfo;
    private readonly GetIndex hostIndex;
    private readonly OpenStream open;
    private readonly StreamOperation start;
    private readonly StreamOperation active;
    private readonly StreamOperation abort;
    private readonly StreamOperation close;
    private readonly GetInfo errorText;

    public PortAudioWdm(string path)
    {
        library = NativeLibrary.Load(path);
        try
        {
            terminate = Bind<GetInt>("Pa_Terminate");
            deviceCount = Bind<GetInt>("Pa_GetDeviceCount");
            deviceInfo = Bind<GetInfo>("Pa_GetDeviceInfo");
            hostInfo = Bind<GetInfo>("Pa_GetHostApiInfo");
            hostIndex = Bind<GetIndex>("Pa_HostApiTypeIdToHostApiIndex");
            open = Bind<OpenStream>("Pa_OpenStream");
            start = Bind<StreamOperation>("Pa_StartStream");
            active = Bind<StreamOperation>("Pa_IsStreamActive");
            abort = Bind<StreamOperation>("Pa_AbortStream");
            close = Bind<StreamOperation>("Pa_CloseStream");
            errorText = Bind<GetInfo>("Pa_GetErrorText");
            Check(Bind<GetInt>("Pa_Initialize")(), "初期化");
        }
        catch
        {
            NativeLibrary.Free(library);
            throw;
        }
    }

    public bool IsAvailable => hostIndex(WdmKs) >= 0;

    public int DefaultSampleRate(int index)
    {
        if (WdmDevice(index) is not DeviceInfo device || device.DefaultSampleRate is < 8_000 or > 192_000)
            throw new InvalidOperationException("指定されたWDM-KS出力の既定サンプルレートを取得できません。");
        return (int)device.DefaultSampleRate;
    }

    public int FindOutput(string name)
    {
        int count = deviceCount();
        Check(count, "機器の列挙");
        int match = -1;
        for (int index = 0; index < count; index++)
        {
            if (WdmDevice(index) is not DeviceInfo device || device.MaxOutputChannels < 2 ||
                !string.Equals(Decode(device.Name), name, StringComparison.Ordinal))
                continue;
            if (match >= 0)
                throw new InvalidOperationException("同名のWDM-KS出力が複数あり選択先を特定できません。");
            match = index;
        }
        return match >= 0 ? match : throw new InvalidOperationException("指定されたWDM-KS出力がありません。");
    }

    public delegate bool Fill(Span<float> output);

    public unsafe void Stream(int index, int rate, Fill fill, Task reader, Action ready)
    {
        if (WdmDevice(index) is not DeviceInfo device || device.MaxOutputChannels < 2)
            throw new InvalidOperationException("指定されたステレオWDM-KS出力がありません。");
        var output = new StreamParameters
        {
            Device = index, ChannelCount = 2, SampleFormat = Float32,
            SuggestedLatency = device.DefaultLowOutputLatency
        };
        StreamCallback callback = (_, outputBuffer, frames, _, _, _) =>
        {
            if (outputBuffer == 0 || frames > int.MaxValue / 2)
                return 2;
            return fill(new Span<float>((void*)outputBuffer, (int)frames * 2)) ? 0 : 2;
        };
        Check(open(out nint stream, 0, ref output, rate, 0, 0, callback, 0), "出力を開く");
        try
        {
            Check(start(stream), "再生を開始");
            ready();
            while (!reader.IsCompleted)
            {
                int state = active(stream);
                Check(state, "再生状態の確認");
                if (state == 0)
                    throw new InvalidOperationException("WDM-KS出力が停止しました。");
                Thread.Sleep(20);
            }
            reader.GetAwaiter().GetResult();
        }
        finally
        {
            if (active(stream) == 1)
                _ = abort(stream);
            int result = close(stream);
            GC.KeepAlive(callback);
            Check(result, "出力を解放");
        }
    }

    public object[] List()
    {
        int count = deviceCount();
        Check(count, "機器の列挙");
        var devices = new List<object>();
        for (int index = 0; index < count; index++)
        {
            if (WdmDevice(index) is not DeviceInfo device)
                continue;
            devices.Add(new { id = index, name = Decode(device.Name), outputChannels = device.MaxOutputChannels,
                defaultSampleRate = device.DefaultSampleRate });
        }
        return devices.ToArray();
    }

    public unsafe int Probe(int index, SyntheticPcm source)
    {
        if (WdmDevice(index) is not DeviceInfo device || device.MaxOutputChannels < 2)
            throw new InvalidOperationException("指定されたステレオWDM-KS出力がありません。");
        var output = new StreamParameters
        {
            Device = index,
            ChannelCount = 2,
            SampleFormat = Float32,
            SuggestedLatency = device.DefaultLowOutputLatency,
        };
        StreamCallback callback = (_, outputBuffer, frames, _, _, _) =>
        {
            if (outputBuffer == 0 || frames > int.MaxValue / 2)
                return 2; // paAbort
            source.Fill(new Span<float>((void*)outputBuffer, (int)frames * 2));
            return 0; // paContinue
        };

        Check(open(out nint stream, 0, ref output, source.WaveFormat.SampleRate, 0, 0, callback, 0), "出力を開く");
        try
        {
            Check(start(stream), "再生を開始");
            var clock = Stopwatch.StartNew();
            while (source.FramesRead < source.TestFrames && clock.Elapsed < TimeSpan.FromSeconds(4))
            {
                int streamActive = active(stream);
                Check(streamActive, "ストリームの状態確認");
                if (streamActive == 0)
                    throw new InvalidOperationException("WDM-KS出力が途中で停止しました。");
                Thread.Sleep(10);
            }
            if (source.FramesRead < source.TestFrames)
                throw new TimeoutException("WDM-KSから音声フレームが要求されませんでした。");
            Thread.Sleep(150);
            return source.FramesRead;
        }
        finally
        {
            if (active(stream) == 1)
                _ = abort(stream);
            int result = close(stream);
            GC.KeepAlive(callback);
            Check(result, "出力を解放");
        }
    }

    public void Dispose()
    {
        try
        {
            _ = terminate();
        }
        finally
        {
            NativeLibrary.Free(library);
        }
    }

    private DeviceInfo? WdmDevice(int index)
    {
        nint pointer = deviceInfo(index);
        if (pointer == 0)
            return null;
        var device = Marshal.PtrToStructure<DeviceInfo>(pointer);
        nint host = hostInfo(device.HostApi);
        if (host == 0 || Marshal.PtrToStructure<HostInfo>(host).Type != WdmKs || device.MaxOutputChannels <= 0)
            return null;
        return device;
    }

    private T Bind<T>(string symbol) where T : Delegate =>
        Marshal.GetDelegateForFunctionPointer<T>(NativeLibrary.GetExport(library, symbol));

    private void Check(int code, string action)
    {
        if (code < 0)
            throw new InvalidOperationException($"WDM-KSの{action}に失敗しました ({code})。{Decode(errorText(code))}");
    }

    private static string Decode(nint text) => Marshal.PtrToStringUTF8(text) ?? "";

    [StructLayout(LayoutKind.Sequential)]
    private struct HostInfo
    {
        public int Version;
        public int Type;
        public nint Name;
        public int DeviceCount;
        public int DefaultInputDevice;
        public int DefaultOutputDevice;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct DeviceInfo
    {
        public int Version;
        public nint Name;
        public int HostApi;
        public int MaxInputChannels;
        public int MaxOutputChannels;
        public double DefaultLowInputLatency;
        public double DefaultLowOutputLatency;
        public double DefaultHighInputLatency;
        public double DefaultHighOutputLatency;
        public double DefaultSampleRate;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct StreamParameters
    {
        public int Device;
        public int ChannelCount;
        public uint SampleFormat;
        public double SuggestedLatency;
        public nint HostInfo;
    }

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    private delegate int GetInt();

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    private delegate int GetIndex(int type);

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    private delegate nint GetInfo(int index);

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    private delegate int StreamOperation(nint stream);

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    private delegate int StreamCallback(nint input, nint output, uint frames, nint timeInfo, uint flags, nint data);

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    private delegate int OpenStream(out nint stream, nint input, ref StreamParameters output, double rate,
        uint framesPerBuffer, uint flags, StreamCallback callback, nint data);
}
