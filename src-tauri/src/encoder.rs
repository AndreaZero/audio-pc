use std::io::{self, Seek, SeekFrom, Write};
use std::ptr::NonNull;

use mp3lame_sys::*;
use serde::Deserialize;

pub const RATE: usize = 48_000;
pub const CHANNELS: usize = 2;
pub const FRAME_BYTES: usize = CHANNELS * 2;
const BLOCK_FRAMES: usize = 4096;
const BLOCK_BYTES: usize = BLOCK_FRAMES * FRAME_BYTES;
const MP3_BUFFER_BYTES: usize = BLOCK_FRAMES * 5 / 4 + 7200;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Wav,
    Mp3,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Wav => "wav",
            Self::Mp3 => "mp3",
        }
    }
}

pub struct Encoder<W: Write + Seek> {
    writer: W,
    frames: u64,
    mp3: Option<Mp3>,
}

impl<W: Write + Seek> Encoder<W> {
    pub fn new(mut writer: W, format: Format) -> io::Result<Self> {
        let mp3 = match format {
            Format::Wav => {
                writer.write_all(&wav_header(0))?;
                None
            }
            Format::Mp3 => Some(Mp3::new()?),
        };
        Ok(Self {
            writer,
            frames: 0,
            mp3,
        })
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    pub fn write_pcm(&mut self, pcm: &[u8]) -> io::Result<()> {
        if let Some(mp3) = &mut self.mp3 {
            for block in pcm.chunks(BLOCK_BYTES) {
                self.writer.write_all(mp3.encode(block)?)?;
            }
        } else {
            self.writer.write_all(pcm)?;
        }
        self.frames += (pcm.len() / FRAME_BYTES) as u64;
        Ok(())
    }

    pub fn silence_until(&mut self, frame: u64) -> io::Result<()> {
        static SILENCE: [u8; BLOCK_BYTES] = [0; BLOCK_BYTES];
        while self.frames < frame {
            let count = (frame - self.frames).min(BLOCK_FRAMES as u64) as usize;
            self.write_pcm(&SILENCE[..count * FRAME_BYTES])?;
        }
        Ok(())
    }

    pub fn finish(mut self) -> io::Result<()> {
        if let Some(mp3) = &mut self.mp3 {
            self.writer.write_all(mp3.flush()?)?;
            self.writer.seek(SeekFrom::Start(0))?;
            self.writer.write_all(mp3.tag()?)?;
        } else {
            self.writer.seek(SeekFrom::Start(0))?;
            self.writer.write_all(&wav_header(self.frames))?;
        }
        self.writer.flush()
    }
}

fn wav_header(frames: u64) -> Vec<u8> {
    let data_size = frames * FRAME_BYTES as u64;
    let riff_size = data_size + 72;
    let rf64 = riff_size > u32::MAX as u64;
    let mut header = Vec::with_capacity(80);
    header.extend(if rf64 { b"RF64" } else { b"RIFF" });
    header.extend((riff_size.min(u32::MAX as u64) as u32).to_le_bytes());
    header.extend(b"WAVE");
    // Reserve room to finalize long recordings as RF64 without moving PCM data.
    header.extend(if rf64 { b"ds64" } else { b"JUNK" });
    header.extend(28u32.to_le_bytes());
    if rf64 {
        header.extend(riff_size.to_le_bytes());
        header.extend(data_size.to_le_bytes());
        header.extend(frames.to_le_bytes());
        header.extend(0u32.to_le_bytes());
    } else {
        header.extend([0; 28]);
    }
    header.extend(b"fmt ");
    header.extend(16u32.to_le_bytes());
    header.extend(1u16.to_le_bytes());
    header.extend((CHANNELS as u16).to_le_bytes());
    header.extend((RATE as u32).to_le_bytes());
    header.extend(((RATE * FRAME_BYTES) as u32).to_le_bytes());
    header.extend((FRAME_BYTES as u16).to_le_bytes());
    header.extend(16u16.to_le_bytes());
    header.extend(b"data");
    header.extend((if rf64 { u32::MAX } else { data_size as u32 }).to_le_bytes());
    header
}

struct Mp3 {
    handle: NonNull<lame_global_flags>,
    output: Vec<u8>,
    input: Vec<i16>,
}

impl Mp3 {
    fn new() -> io::Result<Self> {
        let encoder = Self {
            handle: NonNull::new(unsafe { lame_init() }).ok_or_else(|| {
                io::Error::other("Impossibile inizializzare il codificatore MP3.")
            })?,
            output: vec![0; MP3_BUFFER_BYTES],
            input: vec![0; BLOCK_FRAMES * CHANNELS],
        };
        let handle = encoder.handle.as_ptr();
        // The handle is exclusively owned by this encoder and closed in Drop.
        unsafe {
            check(lame_set_in_samplerate(handle, RATE as i32))?;
            check(lame_set_out_samplerate(handle, RATE as i32))?;
            check(lame_set_num_channels(handle, CHANNELS as i32))?;
            check(lame_set_brate(handle, 192))?;
            check(lame_set_quality(handle, 3))?;
            check(lame_set_bWriteVbrTag(handle, 1))?;
            lame_set_write_id3tag_automatic(handle, 0);
            check(lame_init_params(handle))?;
        }
        Ok(encoder)
    }

    fn encode(&mut self, pcm: &[u8]) -> io::Result<&[u8]> {
        for (sample, bytes) in self.input.iter_mut().zip(pcm.chunks_exact(2)) {
            *sample = i16::from_le_bytes([bytes[0], bytes[1]]);
        }
        // LAME takes a frame count per channel and a preallocated output buffer.
        let count = unsafe {
            lame_encode_buffer_interleaved(
                self.handle.as_ptr(),
                self.input.as_mut_ptr(),
                (pcm.len() / FRAME_BYTES) as i32,
                self.output.as_mut_ptr(),
                self.output.len() as i32,
            )
        };
        Ok(&self.output[..check(count)?])
    }

    fn flush(&mut self) -> io::Result<&[u8]> {
        let count = unsafe {
            lame_encode_flush(
                self.handle.as_ptr(),
                self.output.as_mut_ptr(),
                self.output.len() as i32,
            )
        };
        Ok(&self.output[..check(count)?])
    }

    fn tag(&mut self) -> io::Result<&[u8]> {
        let count = unsafe {
            lame_get_lametag_frame(
                self.handle.as_ptr(),
                self.output.as_mut_ptr(),
                self.output.len(),
            )
        };
        self.output
            .get(..count)
            .ok_or_else(|| io::Error::other("Impossibile completare l'intestazione MP3."))
    }
}

impl Drop for Mp3 {
    fn drop(&mut self) {
        unsafe { lame_close(self.handle.as_ptr()) };
    }
}

fn check(result: i32) -> io::Result<usize> {
    usize::try_from(result)
        .map_err(|_| io::Error::other(format!("Errore di codifica MP3 ({result}).")))
}
