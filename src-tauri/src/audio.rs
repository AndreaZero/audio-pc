use std::fs::File;
use std::io::{self, BufWriter};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{Manager, WebviewWindow};
use wasapi::{
    AudioCaptureClient, AudioClient, DeviceEnumerator, DeviceState, Direction, SampleType,
    StreamMode, WasapiError, WaveFormat,
};
use windows::Win32::System::Com::CoUninitialize;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

use crate::destination;
use crate::encoder::{CHANNELS, Encoder, FRAME_BYTES, Format, RATE};
use crate::library::Library;

struct AudioApartment;

impl AudioApartment {
    fn new() -> Result<Self, String> {
        wasapi::initialize_mta()
            .ok()
            .map_err(|error| error.to_string())?;
        Ok(Self)
    }
}

impl Drop for AudioApartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

#[derive(Serialize)]
pub struct Device {
    id: String,
    name: String,
}

#[derive(Serialize)]
pub struct DeviceList {
    default_name: Option<String>,
    devices: Vec<Device>,
}

#[derive(Serialize)]
pub struct Devices {
    outputs: DeviceList,
    microphones: DeviceList,
}

pub fn devices() -> Result<Devices, String> {
    let _apartment = AudioApartment::new()?;
    let enumerator = DeviceEnumerator::new().map_err(|error| error.to_string())?;
    Ok(Devices {
        outputs: device_list(&enumerator, Direction::Render)?,
        microphones: device_list(&enumerator, Direction::Capture)?,
    })
}

fn device_list(enumerator: &DeviceEnumerator, direction: Direction) -> Result<DeviceList, String> {
    let collection = enumerator
        .get_device_collection(direction)
        .map_err(|error| error.to_string())?;
    let default_name = enumerator.get_default_device(direction).ok().map(|device| {
        device
            .get_friendlyname()
            .unwrap_or_else(|_| "Windows".into())
    });
    let mut devices: Vec<_> = collection
        .into_iter()
        .filter_map(|result| {
            let device = result.ok()?;
            Some(Device {
                id: device.get_id().ok()?,
                name: device.get_friendlyname().ok()?,
            })
        })
        .collect();
    devices.sort_by_cached_key(|device| device.name.to_lowercase());
    Ok(DeviceList {
        default_name,
        devices,
    })
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    System,
    Microphone,
    Both,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Microphone => "microphone",
            Self::Both => "both",
        }
    }

    fn sources(self) -> &'static [Source] {
        match self {
            Self::System => &[Source::System],
            Self::Microphone => &[Source::Microphone],
            Self::Both => &[Source::System, Source::Microphone],
        }
    }
}

#[derive(Deserialize)]
pub struct CaptureOptions {
    pub mode: Mode,
    pub output: Option<String>,
    pub microphone: Option<String>,
    pub format: Format,
}

#[derive(Clone, Copy)]
enum Source {
    System,
    Microphone,
}

impl Source {
    fn direction(self) -> Direction {
        match self {
            Self::System => Direction::Render,
            Self::Microphone => Direction::Capture,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::System => "Audio PC",
            Self::Microphone => "Microfono",
        }
    }

    fn suffix(self, mode: Mode) -> &'static str {
        match (self, mode) {
            (Self::System, Mode::Both) => " - PC",
            (Self::System, _) => "",
            (Self::Microphone, _) => " - MIC",
        }
    }

    fn device_id(self, options: &CaptureOptions) -> Option<&str> {
        match self {
            Self::System => options.output.as_deref(),
            Self::Microphone => options.microphone.as_deref(),
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum Status {
    Idle,
    Starting,
    Recording {
        elapsed_ms: u64,
    },
    Saving,
    Saved {
        files: Vec<PathBuf>,
        history_ids: Vec<i64>,
        elapsed_ms: u64,
        warning: Option<String>,
    },
    Failed {
        message: String,
    },
}

impl Status {
    fn active(&self) -> bool {
        matches!(self, Self::Starting | Self::Recording { .. } | Self::Saving)
    }
}

struct Progress {
    status: Status,
    started: Option<Instant>,
    close_after_save: bool,
}

struct Session {
    stop: Sender<()>,
    progress: Arc<Mutex<Progress>>,
}

#[derive(Default)]
pub struct Recorder {
    session: Option<Session>,
}

impl Recorder {
    pub fn status(&self) -> Status {
        let Some(session) = &self.session else {
            return Status::Idle;
        };
        let progress = session.progress.lock().unwrap();
        if matches!(progress.status, Status::Recording { .. })
            && let Some(started) = progress.started
        {
            return Status::Recording {
                elapsed_ms: started.elapsed().as_millis() as u64,
            };
        }
        progress.status.clone()
    }

    pub fn start(
        &mut self,
        window: WebviewWindow,
        folder: PathBuf,
        options: CaptureOptions,
    ) -> Result<(), String> {
        if self.status().active() {
            return Err("C'è già una registrazione in corso.".into());
        }
        let (stop, signal) = mpsc::channel();
        let progress = Arc::new(Mutex::new(Progress {
            status: Status::Starting,
            started: None,
            close_after_save: false,
        }));
        let worker_progress = Arc::clone(&progress);
        thread::Builder::new()
            .name("wasapi-capture".into())
            .spawn(move || {
                let format = options.format;
                let result = record(folder, options, signal, &worker_progress);
                let status = match result {
                    Ok(saved) => {
                        let mut warnings = saved.warnings;
                        let history_ids = match window
                            .state::<Library>()
                            .add_recordings(&saved.tracks, format)
                        {
                            Ok(ids) => ids,
                            Err(error) => {
                                warnings.push(format!("Cronologia non aggiornata. {error}"));
                                Vec::new()
                            }
                        };
                        Status::Saved {
                            files: saved.tracks.into_iter().map(|track| track.path).collect(),
                            elapsed_ms: saved.frames * 1000 / RATE as u64,
                            history_ids,
                            warning: (!warnings.is_empty()).then(|| warnings.join(" ")),
                        }
                    }
                    Err(message) => Status::Failed { message },
                };
                let close = {
                    let mut progress = worker_progress.lock().unwrap();
                    progress.status = status;
                    progress.close_after_save
                        && matches!(progress.status, Status::Saved { warning: None, .. })
                };
                if close {
                    let _ = window.destroy();
                }
            })
            .map_err(|error| format!("Impossibile avviare la registrazione. {error}"))?;
        self.session = Some(Session { stop, progress });
        Ok(())
    }

    pub fn request_stop(&self, close_after_save: bool) -> bool {
        let Some(session) = &self.session else {
            return false;
        };
        let mut progress = session.progress.lock().unwrap();
        if !progress.status.active() {
            return false;
        }
        progress.close_after_save |= close_after_save;
        if !matches!(progress.status, Status::Saving) {
            progress.status = Status::Saving;
            let _ = session.stop.send(());
        }
        true
    }
}

pub struct SavedTrack {
    pub path: PathBuf,
    pub device: String,
    pub duration_ms: u64,
}

struct SavedRecording {
    tracks: Vec<SavedTrack>,
    frames: u64,
    warnings: Vec<String>,
}

struct Track {
    source: Source,
    device: String,
    client: AudioClient,
    capture: AudioCaptureClient,
    buffer: Vec<u8>,
    file: tempfile::NamedTempFile,
    encoder: Encoder<BufWriter<File>>,
    received_packet: bool,
    read_failed: bool,
    write_failed: bool,
}

enum PumpError {
    Capture(WasapiError),
    Write(io::Error),
}

impl Track {
    fn open(
        enumerator: &DeviceEnumerator,
        source: Source,
        folder: &Path,
        options: &CaptureOptions,
    ) -> Result<Self, String> {
        let direction = source.direction();
        let device = match source.device_id(options) {
            Some(id) => enumerator.get_device(id),
            None => enumerator.get_default_device(direction),
        }
        .map_err(|error| format!("{} non disponibile. {error}", source.label()))?;
        if device.get_direction() != direction
            || !matches!(device.get_state(), Ok(DeviceState::Active))
        {
            return Err(format!(
                "{} non disponibile. Seleziona un dispositivo attivo.",
                source.label()
            ));
        }
        let name = device
            .get_friendlyname()
            .unwrap_or_else(|_| source.label().into());
        let mut client = device
            .get_iaudioclient()
            .map_err(|error| capture_error(source, error))?;
        let pcm = WaveFormat::new(16, 16, SampleType::Int, RATE, CHANNELS, None);
        client
            .initialize_client(
                &pcm,
                Direction::Capture,
                StreamMode::PollingShared {
                    autoconvert: true,
                    buffer_duration_hns: 2_000_000,
                },
                None,
            )
            .map_err(|error| capture_error(source, error))?;
        let capture = client
            .get_audiocaptureclient()
            .map_err(|error| capture_error(source, error))?;
        let buffer_frames = client
            .get_buffer_size()
            .map_err(|error| capture_error(source, error))?;
        let file = tempfile::Builder::new()
            .prefix(".audio-pc-")
            .suffix(".tmp")
            .tempfile_in(folder)
            .map_err(|error| write_error(source, error))?;
        let writer = file
            .as_file()
            .try_clone()
            .map_err(|error| write_error(source, error))?;
        let encoder = Encoder::new(BufWriter::new(writer), options.format)
            .map_err(|error| write_error(source, error))?;
        Ok(Self {
            source,
            device: name,
            client,
            capture,
            file,
            encoder,
            buffer: vec![0; buffer_frames as usize * FRAME_BYTES],
            received_packet: false,
            read_failed: false,
            write_failed: false,
        })
    }

    fn pump(&mut self, clock: &CaptureClock, end_frame: Option<u64>) -> Result<(), PumpError> {
        // Bound each pass so a busy device cannot starve the other track.
        for _ in 0..32 {
            if self
                .capture
                .get_next_packet_size()
                .map_err(PumpError::Capture)?
                .unwrap_or(0)
                == 0
            {
                break;
            }
            let (frames, info) = self
                .capture
                .read_from_device(&mut self.buffer)
                .map_err(PumpError::Capture)?;
            if frames == 0 {
                break;
            }
            let written = self.encoder.frames() as i128;
            let packet_time = clock.packet_frame(info.timestamp);
            let limit = end_frame.unwrap_or(u64::MAX);
            let has_clock = !info.flags.timestamp_error
                && packet_time >= -(RATE as i128)
                && packet_time <= clock.elapsed_frames() as i128 + RATE as i128 / 10;
            // Both tracks share one clock. Preserve small driver jitter within continuous audio.
            let position = if has_clock
                && (!self.received_packet || (packet_time - written).abs() > RATE as i128 / 50)
            {
                packet_time
            } else {
                written
            };
            self.received_packet = true;
            let skip = (written - position).clamp(0, frames as i128) as usize;
            self.encoder
                .silence_until((position.max(0) as u64).min(limit))
                .map_err(PumpError::Write)?;
            let count =
                (frames as usize - skip).min(limit.saturating_sub(self.encoder.frames()) as usize);
            let packet = &self.buffer[skip * FRAME_BYTES..(skip + count) * FRAME_BYTES];
            if !packet.is_empty() {
                self.encoder.write_pcm(packet).map_err(PumpError::Write)?;
            }
        }
        Ok(())
    }

    fn finish(mut self, end_frame: u64, path: PathBuf) -> io::Result<SavedTrack> {
        self.encoder.silence_until(end_frame)?;
        let duration_ms = self.encoder.frames() * 1000 / RATE as u64;
        self.encoder.finish()?;
        self.file.as_file().sync_all()?;
        self.file
            .persist_noclobber(&path)
            .map_err(|error| error.error)?;
        Ok(SavedTrack {
            path,
            device: self.device,
            duration_ms,
        })
    }
}

fn record(
    folder: PathBuf,
    options: CaptureOptions,
    signal: Receiver<()>,
    progress: &Mutex<Progress>,
) -> Result<SavedRecording, String> {
    let _apartment = AudioApartment::new()?;
    let enumerator = DeviceEnumerator::new().map_err(|error| error.to_string())?;
    destination::create_folder(&folder)?;
    let mut tracks = options
        .mode
        .sources()
        .iter()
        .map(|&source| Track::open(&enumerator, source, &folder, &options))
        .collect::<Result<Vec<_>, _>>()?;
    let clock = CaptureClock {
        origin: qpc_timestamp()?,
        started: Instant::now(),
    };
    for (index, track) in tracks.iter().enumerate() {
        if let Err(error) = track.client.start_stream() {
            for started in &tracks[..index] {
                let _ = started.client.stop_stream();
            }
            return Err(capture_error(track.source, error));
        }
    }
    {
        let mut current = progress.lock().unwrap();
        if matches!(current.status, Status::Starting) {
            current.status = Status::Recording { elapsed_ms: 0 };
        }
        current.started = Some(clock.started);
    }

    let mut warnings = Vec::new();
    let mut stopping_at = None;
    let end_frame = loop {
        for track in &mut tracks {
            match track.pump(&clock, stopping_at) {
                Ok(()) => {}
                Err(PumpError::Capture(error)) => {
                    track.read_failed = true;
                    warnings.push(capture_error(track.source, error));
                }
                Err(PumpError::Write(error)) => {
                    track.write_failed = true;
                    warnings.push(write_error(track.source, error));
                }
            }
        }
        if let Some(frame) = stopping_at {
            break frame;
        }
        if !warnings.is_empty() {
            break clock.elapsed_frames();
        }
        // Quiet loopback endpoints can stop sending packets. Leave room for delayed packets.
        let silence_frame = clock.elapsed_frames().saturating_sub(RATE as u64 / 5);
        for track in &mut tracks {
            if let Err(error) = track.encoder.silence_until(silence_frame) {
                track.write_failed = true;
                warnings.push(write_error(track.source, error));
            }
        }
        if !warnings.is_empty() {
            break clock.elapsed_frames();
        }
        if !matches!(
            signal.recv_timeout(Duration::from_millis(25)),
            Err(RecvTimeoutError::Timeout)
        ) {
            stopping_at = Some(clock.elapsed_frames());
        }
    };

    progress.lock().unwrap().status = Status::Saving;
    for track in &tracks {
        let _ = track.client.stop_stream();
    }
    let frames = tracks
        .iter()
        .map(|track| track.encoder.frames())
        .fold(end_frame, u64::max);
    let suffixes: Vec<_> = tracks
        .iter()
        .map(|track| track.source.suffix(options.mode))
        .collect();
    let extension = options.format.extension();
    let stem = destination::recording_stem(&folder, &suffixes, extension);
    let mut saved = Vec::with_capacity(tracks.len());
    for track in tracks {
        let source = track.source;
        if track.write_failed || (track.read_failed && !track.received_packet) {
            continue;
        }
        let path = folder.join(format!("{stem}{}.{extension}", source.suffix(options.mode)));
        match track.finish(frames, path) {
            Ok(track) => saved.push(track),
            Err(error) => warnings.push(write_error(source, error)),
        }
    }
    if saved.is_empty() {
        return Err(warnings.join(" "));
    }
    Ok(SavedRecording {
        tracks: saved,
        frames,
        warnings,
    })
}

struct CaptureClock {
    origin: u64,
    started: Instant,
}

impl CaptureClock {
    fn packet_frame(&self, timestamp: u64) -> i128 {
        (timestamp as i128 - self.origin as i128) * RATE as i128 / 10_000_000
    }

    fn elapsed_frames(&self) -> u64 {
        (self.started.elapsed().as_nanos() * RATE as u128 / 1_000_000_000) as u64
    }
}

fn qpc_timestamp() -> Result<u64, String> {
    let (mut counter, mut frequency) = (0, 0);
    unsafe {
        QueryPerformanceFrequency(&mut frequency).map_err(|error| error.to_string())?;
        QueryPerformanceCounter(&mut counter).map_err(|error| error.to_string())?;
    }
    Ok((counter as u128 * 10_000_000 / frequency as u128) as u64)
}

fn capture_error(source: Source, error: WasapiError) -> String {
    format!("{}: acquisizione non disponibile. {error}", source.label())
}

fn write_error(source: Source, error: io::Error) -> String {
    format!(
        "{}: impossibile salvare la registrazione. {error}",
        source.label()
    )
}
