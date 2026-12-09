//! 別プロセスに限定した追加出力方式。通常のWASAPI共有は既存のワーカーを使う。
use crate::{
    audio::buffer::AudioRingBuffer,
    error::{BackendError, Result},
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OutputBackend {
    #[default]
    Wasapi,
    WasapiLow,
    WasapiExclusive,
    WdmKs,
    Asio,
}

impl OutputBackend {
    pub const ALL: [Self; 5] = [
        Self::Wasapi,
        Self::WasapiLow,
        Self::WasapiExclusive,
        Self::WdmKs,
        Self::Asio,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Wasapi => "WASAPI 共有",
            Self::WasapiLow => "WASAPI 低遅延",
            Self::WasapiExclusive => "WASAPI 排他",
            Self::WdmKs => "WDM-KS",
            Self::Asio => "ASIO",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Wasapi => "wasapi",
            Self::WasapiLow => "wasapi-low",
            Self::WasapiExclusive => "wasapi-exclusive",
            Self::WdmKs => "wdm-ks",
            Self::Asio => "asio",
        }
    }

    pub fn windows_endpoint(self) -> bool {
        matches!(self, Self::Wasapi | Self::WasapiLow | Self::WasapiExclusive)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeOutput {
    pub backend: OutputBackend,
    pub device: String,
    pub channels: [u16; 2],
}

#[derive(Default, Deserialize)]
pub struct BridgeCatalog {
    pub asio: Vec<String>,
    #[serde(rename = "wdmKs")]
    pub wdm: WdmCatalog,
}

#[derive(Default, Deserialize)]
pub struct WdmCatalog {
    #[serde(default)]
    pub devices: Vec<WdmDevice>,
}

#[derive(Deserialize)]
pub struct WdmDevice {
    pub name: String,
    #[serde(rename = "outputChannels")]
    pub channels: usize,
}

#[cfg(windows)]
mod win {
    use super::*;
    use crate::audio::format::{DEFAULT_BLOCK_FRAMES, INTERNAL_CHANNELS};
    use crate::windows::{wasapi_render::RenderHandle, worker_status::DeviceWorkerStatus};
    use std::{
        io::{BufRead, BufReader, Read, Write},
        os::windows::process::CommandExt,
        path::PathBuf,
        process::{Child, Command, Stdio},
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc, Arc,
        },
        thread::{self, JoinHandle},
        time::{Duration, Instant},
    };

    const READY: Duration = Duration::from_secs(2);
    const BLOCK_INTERVAL: Duration = Duration::from_millis(10);
    const RESPONSE_LIMIT: u64 = 64 * 1024;

    fn helper() -> Result<(Command, PathBuf)> {
        let folder = std::env::current_exe()?.with_file_name("audio-output");
        let path = folder.join("OutputBackendsProbe.exe");
        if !path.is_file() {
            return Err(BackendError::Audio(
                "追加音声出力の実行ファイルがありません。".into(),
            ));
        }
        let mut command = Command::new(path);
        command
            .creation_flags(0x08000000)
            .stderr(Stdio::null())
            .stdout(Stdio::piped());
        Ok((command, folder.join("portaudio_x64.dll")))
    }

    fn response(child: &mut Child) -> (mpsc::Receiver<String>, JoinHandle<()>) {
        let output = child.stdout.take().expect("子プロセスの標準出力");
        let (send, receive) = mpsc::channel();
        let reader = thread::spawn(move || {
            let output = BufReader::new(output.take(RESPONSE_LIMIT));
            for line in output.lines().map_while(std::result::Result::ok) {
                if send.send(line).is_err() {
                    break;
                }
            }
        });
        (receive, reader)
    }

    fn terminate(child: &mut Child) {
        if child.try_wait().ok().flatten().is_none() {
            let _ = child.kill();
        }
        let _ = child.wait();
    }

    fn ready(receive: &mpsc::Receiver<String>, stop: Option<&AtomicBool>) -> Result<String> {
        let deadline = Instant::now() + READY;
        loop {
            if stop.is_some_and(|flag| flag.load(Ordering::Acquire)) || Instant::now() >= deadline {
                return Err(BackendError::Audio(
                    "追加音声出力の応答がありません。".into(),
                ));
            }
            match receive.recv_timeout(Duration::from_millis(20)) {
                Ok(line) => {
                    let json: serde_json::Value = serde_json::from_str(&line)?;
                    if json["ok"].as_bool() == Some(true) {
                        return Ok(line);
                    }
                    return Err(BackendError::Audio(
                        json["detail"]
                            .as_str()
                            .unwrap_or("追加音声出力に失敗しました。")
                            .into(),
                    ));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(BackendError::Audio("追加音声出力が終了しました。".into()));
                }
            }
        }
    }

    pub fn catalog() -> Result<BridgeCatalog> {
        let (mut command, portaudio) = helper()?;
        command.arg("list").stdin(Stdio::null());
        if portaudio.is_file() {
            command.arg("--portaudio").arg(portaudio);
        }
        let mut child = command.spawn()?;
        let (receive, reader) = response(&mut child);
        let result =
            ready(&receive, None).and_then(|line| serde_json::from_str(&line).map_err(Into::into));
        terminate(&mut child);
        let _ = reader.join();
        result
    }

    pub fn start(output: BridgeOutput, ring: AudioRingBuffer) -> Result<RenderHandle> {
        let (mut command, portaudio) = helper()?;
        command
            .arg("stream")
            .arg(output.backend.key())
            .arg(&output.device)
            .stdin(Stdio::piped());
        if output.backend == OutputBackend::Asio {
            command
                .arg("--channels")
                .arg(output.channels[0].to_string())
                .arg(output.channels[1].to_string());
        }
        if output.backend == OutputBackend::WdmKs {
            if !portaudio.is_file() {
                return Err(BackendError::Audio(
                    "WDM-KS用のPortAudioが見つかりません。".into(),
                ));
            }
            command.arg("--portaudio").arg(portaudio);
        }
        let state = DeviceWorkerStatus::capture(output.backend.key());
        let worker_state = state.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let probe = Arc::new(crate::audio::level_probe::LevelProbe::default());
        let worker_probe = probe.clone();
        let join = thread::Builder::new()
            .name("spk-render-bridge".into())
            .spawn(move || {
                while !worker_stop.load(Ordering::Acquire) {
                    match pump(
                        &mut command,
                        ring.clone(),
                        worker_stop.clone(),
                        &worker_state,
                        output.backend,
                        worker_probe.clone(),
                    ) {
                        Ok(()) => break,
                        Err(error) => worker_state.reconnecting(error.to_string()),
                    }
                    for _ in 0..25 {
                        if worker_stop.load(Ordering::Acquire) {
                            break;
                        }
                        thread::sleep(Duration::from_millis(20));
                    }
                }
                worker_state.stopped();
            })?;
        Ok(RenderHandle::from_bridge(stop, join, state, probe))
    }

    fn pump(
        command: &mut Command,
        ring: AudioRingBuffer,
        stop: Arc<AtomicBool>,
        state: &DeviceWorkerStatus,
        backend: OutputBackend,
        probe: Arc<crate::audio::level_probe::LevelProbe>,
    ) -> Result<()> {
        let mut child = command.spawn()?;
        let mut input = child.stdin.take().expect("子プロセスの標準入力");
        let (receive, reader) = response(&mut child);
        if let Err(error) = ready(&receive, Some(&stop)) {
            terminate(&mut child);
            let _ = reader.join();
            return Err(error);
        }
        state.running_with_method(backend.key());
        let feeding = Arc::new(AtomicBool::new(true));
        let active = feeding.clone();
        let feed = thread::spawn(move || {
            const SAMPLES: usize = DEFAULT_BLOCK_FRAMES * INTERNAL_CHANNELS as usize;
            let mut pcm = [0.0f32; SAMPLES];
            let mut bytes = [0u8; SAMPLES * size_of::<f32>()];
            let mut at = Instant::now();
            while active.load(Ordering::Acquire) {
                pcm.fill(0.0);
                ring.trim_live_frames(DEFAULT_BLOCK_FRAMES * 2);
                ring.pop_into(&mut pcm);
                for (sample, target) in pcm.iter().zip(bytes.chunks_exact_mut(4)) {
                    target.copy_from_slice(&sample.to_le_bytes());
                }
                if input.write_all(&bytes).is_err() {
                    break;
                }
                probe.observe(&pcm, crate::audio::clock::now_100ns(), 48_000, 2);
                at += BLOCK_INTERVAL;
                match at.checked_duration_since(Instant::now()) {
                    Some(delay) => thread::sleep(delay),
                    None => at = Instant::now(),
                }
            }
        });
        let result = loop {
            if stop.load(Ordering::Acquire) {
                break Ok(());
            }
            match child.try_wait() {
                Ok(None) if !feed.is_finished() => thread::sleep(Duration::from_millis(20)),
                Ok(_) => break Err(BackendError::Audio("追加音声出力が停止しました。".into())),
                Err(error) => break Err(error.into()),
            }
        };
        feeding.store(false, Ordering::Release);
        let deadline = Instant::now() + Duration::from_millis(300);
        while Instant::now() < deadline && matches!(child.try_wait(), Ok(None)) {
            thread::sleep(Duration::from_millis(15));
        }
        terminate(&mut child);
        let _ = feed.join();
        let _ = reader.join();
        if result.is_err() {
            if let Ok(line) = receive.try_recv() {
                if let Ok(json) = serde_json::from_str::<serde_json::Value>(&line) {
                    if let Some(detail) = json["detail"].as_str() {
                        return Err(BackendError::Audio(detail.into()));
                    }
                }
            }
        }
        result
    }
}

#[cfg(windows)]
pub use win::{catalog, start};

#[cfg(not(windows))]
pub fn catalog() -> Result<BridgeCatalog> {
    Err(BackendError::Audio(
        "Windowsの追加音声出力に対応していません。".into(),
    ))
}

#[cfg(not(windows))]
pub fn start(_: BridgeOutput, _: AudioRingBuffer) -> Result<super::wasapi_render::RenderHandle> {
    Err(BackendError::Audio(
        "Windowsの追加音声出力に対応していません。".into(),
    ))
}
