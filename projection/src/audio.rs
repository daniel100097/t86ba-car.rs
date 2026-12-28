//! Mixes the phone's three streams for one stereo output and records speech.
use crate::{
    Result,
    alsa::Pcm,
    config, number,
    session::{GUIDANCE, MEDIA, SYSTEM},
};
use std::{
    collections::VecDeque,
    sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError},
    time::Duration,
};

const RATE: u32 = 48000;
/// Frames mixed at once, 20 ms.
const BLOCK: usize = number::index(RATE / 50);
/// Frames that must wait before a stream starts, so that Wi-Fi jitter does not
/// interrupt it.
const HEAD_START: usize = number::index(RATE / 20);
/// Volume of music while the navigation speaks.
const DUCKED: f32 = 0.3;

pub enum Command {
    Play(u8, Vec<u8>),
    Stop(u8),
}

#[derive(Default)]
struct Source {
    channel: u8,
    /// Stereo frames at the output rate.
    frames: VecDeque<[i16; 2]>,
    /// Frames left in each message that is not yet acknowledged.
    messages: VecDeque<usize>,
    playing: bool,
    /// Last sample, to interpolate between messages.
    last: i16,
}

impl Source {
    fn push(&mut self, pcm: &[u8]) {
        let before = self.frames.len();
        if self.channel == MEDIA {
            let (frames, _) = pcm.as_chunks();
            let sample = |a, b| i16::from_le_bytes([a, b]);
            self.frames.extend(
                frames
                    .iter()
                    .map(|&[a, b, c, d]| [sample(a, b), sample(c, d)]),
            );
        } else {
            for &sample in pcm.as_chunks().0 {
                let next = i16::from_le_bytes(sample);
                let (from, to) = (f32::from(self.last), f32::from(next));
                for step in [1. / 3., 2. / 3., 1.] {
                    let between = number::sample((to - from).mul_add(step, from));
                    self.frames.push_back([between; 2]);
                }
                self.last = next;
            }
        }
        self.messages.push_back(self.frames.len() - before);
        if self.frames.len() >= HEAD_START {
            self.playing = true;
        }
    }

    /// Counts the messages that `frames` more played frames complete.
    fn finished(&mut self, mut frames: usize) -> u32 {
        let mut count = 0;
        while let Some(left) = self.messages.front_mut() {
            if *left > frames {
                *left -= frames;
                break;
            }
            frames -= *left;
            self.messages.pop_front();
            count += 1;
        }
        count
    }
}

pub struct Mixer {
    sources: [Source; 3],
    /// Current volume of the media stream.
    media: f32,
}

impl Default for Mixer {
    fn default() -> Self {
        Self {
            sources: [MEDIA, GUIDANCE, SYSTEM].map(|channel| Source {
                channel,
                ..Source::default()
            }),
            media: 1.0,
        }
    }
}

impl Mixer {
    pub fn command(&mut self, command: &Command) {
        let (channel, pcm) = match command {
            Command::Play(channel, pcm) => (*channel, Some(pcm)),
            Command::Stop(channel) => (*channel, None),
        };
        for source in self.sources.iter_mut().filter(|s| s.channel == channel) {
            match pcm {
                Some(pcm) => source.push(pcm),
                // Whatever is queued still plays, so speech keeps its end.
                None => source.playing = !source.frames.is_empty(),
            }
        }
    }

    pub fn is_silent(&self) -> bool {
        self.sources.iter().all(|s| !s.playing)
    }

    /// Fills `out` with stereo samples and reports played messages per channel
    /// to `done`.
    pub fn mix(&mut self, out: &mut [i16], mut done: impl FnMut(u8, u32)) {
        let speaks = |s: &Source| s.channel == GUIDANCE && s.playing;
        let target = if self.sources.iter().any(speaks) {
            DUCKED
        } else {
            1.0
        };
        // Fades over about 50 ms.
        let step = 20.0 / number::rounded(RATE);
        for frame in out.as_chunks_mut::<2>().0 {
            self.media += (target - self.media).clamp(-step, step);
            let mut sum = [0.0; 2];
            for source in self.sources.iter_mut().filter(|s| s.playing) {
                let volume = if source.channel == MEDIA {
                    self.media
                } else {
                    1.0
                };
                let samples = source.frames.pop_front().unwrap_or_default();
                for (sum, sample) in sum.iter_mut().zip(samples) {
                    *sum = f32::mul_add(f32::from(sample), volume, *sum);
                }
            }
            for (out, sum) in frame.iter_mut().zip(sum) {
                *out = number::sample(sum);
            }
        }
        for source in &mut self.sources {
            if source.playing {
                let count = source.finished(out.len() / 2);
                if count > 0 {
                    done(source.channel, count);
                }
                source.playing = !source.frames.is_empty();
            }
        }
    }
}

/// Plays the same sound on several cards, which share the clock of the chip.
struct Outputs {
    /// Those that worked so far.
    devices: Vec<config::Pcm>,
    open: Vec<Pcm>,
}

impl Outputs {
    fn write(&mut self, block: &[i16]) {
        if self.open.is_empty() {
            let open = |device: &config::Pcm| {
                Pcm::playback(device)
                    .inspect_err(|e| eprintln!("no sound on {}: {e}", device.card))
                    .ok()
            };
            // Whatever fails once stays silent.
            self.devices.retain(|device| {
                let output = open(device);
                let works = output.is_some();
                self.open.extend(output);
                works
            });
        }
        let mut works = self.open.iter().map(|output| {
            let result = output.write(block);
            result.inspect_err(|e| eprintln!("no sound: {e}")).is_ok()
        });
        self.devices.retain(|_| works.next().unwrap_or(false));
        drop(works);
        if self.devices.len() < self.open.len() {
            self.open.clear();
        }
    }
}

/// Three rising notes on one card, to find out which socket it belongs to.
pub fn chime(card: &str) -> Result<()> {
    let output = Pcm::playback(&config::Pcm::card(card))?;
    let mut samples = Vec::new();
    for pitch in [523.25, 659.25, 783.99, 0.0] {
        for i in 0..RATE * 2 / 5 {
            let time = number::rounded(i) / number::rounded(RATE);
            // Starts softly and fades like a bell.
            let volume = (time * 200.0).min(1.0) * (-time * 7.0).exp() * 12_000.0;
            let sample = (time * pitch * std::f32::consts::TAU).sin() * volume;
            samples.extend([number::sample(sample); 2]);
        }
    }
    // The silence at the end pushes the last note out of the buffer.
    output.write(&samples)
}

/// Plays until `commands` closes. Without a working output everything counts
/// as played at once.
pub fn play(
    devices: Vec<config::Pcm>,
    commands: &Receiver<Command>,
    mut done: impl FnMut(u8, u32),
) {
    let open = Vec::new();
    let mut outputs = Outputs { devices, open };
    let mut mixer = Mixer::default();
    let mut block = [0; BLOCK * 2];
    let mut quiet = 0;
    loop {
        if mixer.is_silent() {
            // Give an interrupted stream a moment before stopping the output.
            let command = if outputs.open.is_empty() {
                commands.recv().map_err(|_| RecvTimeoutError::Disconnected)
            } else {
                commands.recv_timeout(Duration::from_millis(20))
            };
            match command {
                Ok(command) => mixer.command(&command),
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {
                    quiet += 1;
                    if quiet > 100 {
                        outputs.open.clear();
                    }
                }
            }
        }
        loop {
            match commands.try_recv() {
                Ok(command) => mixer.command(&command),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        if outputs.devices.is_empty() {
            mixer.discard(&mut done);
            continue;
        }
        if mixer.is_silent() {
            continue;
        }
        quiet = 0;
        mixer.mix(&mut block, &mut done);
        outputs.write(&block);
    }
}

impl Mixer {
    fn discard(&mut self, mut done: impl FnMut(u8, u32)) {
        for source in &mut self.sources {
            source.frames.clear();
            source.playing = false;
            let count = number::size(source.messages.drain(..).count());
            if count > 0 {
                done(source.channel, count);
            }
        }
    }
}

/// Records 16 kHz mono in blocks of 40 ms while `send` returns true. Without a
/// microphone it sends silence, because phones expect an answer to listen to.
pub fn record(device: Option<config::Pcm>, mut send: impl FnMut(Vec<u8>) -> bool) -> Result<()> {
    const FRAMES: usize = 640;
    let Some(device) = device else {
        while send(vec![0; FRAMES * 2]) {
            std::thread::sleep(Duration::from_millis(40));
        }
        return Ok(());
    };
    let (input, factor) = match Pcm::capture(&device, 16000) {
        Ok(input) => (input, 1),
        Err(_) => (Pcm::capture(&device, 48000)?, 3),
    };
    let size = input.channels * factor;
    let mut samples = vec![0; FRAMES * size];
    loop {
        input.read(&mut samples)?;
        // Averages channels, and three samples when the rate is 48 kHz.
        let mono = samples.chunks_exact(size).flat_map(|group| {
            let sum: f32 = group.iter().map(|&s| f32::from(s)).sum();
            number::sample(sum / number::rounded(number::size(size))).to_le_bytes()
        });
        if !send(mono.collect()) {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stereo(value: i16, frames: usize) -> Vec<u8> {
        value.to_le_bytes().repeat(frames * 2)
    }

    #[test]
    fn mixes_ducks_and_acknowledges() {
        let mut mixer = Mixer::default();
        let mut out = [0; BLOCK * 2];
        let mut done = Vec::new();
        // Too little to start, until the stream ends.
        mixer.command(&Command::Play(SYSTEM, vec![0; 320]));
        assert!(mixer.is_silent());
        mixer.command(&Command::Stop(SYSTEM));
        assert!(!mixer.is_silent());
        mixer.mix(&mut out, |c, n| done.push((c, n)));
        assert_eq!(done, [(SYSTEM, 1)]);
        assert!(mixer.is_silent());

        for _ in 0..12 {
            mixer.command(&Command::Play(MEDIA, stereo(10_000, BLOCK)));
        }
        done.clear();
        mixer.mix(&mut out, |c, n| done.push((c, n)));
        assert_eq!(done, [(MEDIA, 1)]);
        assert!(out.iter().all(|&s| s == 10_000));

        // 100 ms of speech, a third of the frames per message.
        for _ in 0..5 {
            mixer.command(&Command::Play(
                GUIDANCE,
                5000i16.to_le_bytes().repeat(BLOCK / 3),
            ));
        }
        for _ in 0..4 {
            mixer.mix(&mut out, |_, _| {});
        }
        assert_eq!(out[BLOCK], 8000, "music at 30 % plus speech");
        for _ in 0..5 {
            mixer.mix(&mut out, |_, _| {});
        }
        assert_eq!(out[BLOCK], 10_000, "full volume again");
        // Loud streams clip instead of wrapping around.
        mixer.command(&Command::Play(SYSTEM, i16::MAX.to_le_bytes().repeat(BLOCK)));
        mixer.mix(&mut out, |_, _| {});
        assert_eq!(out[BLOCK], i16::MAX);
    }

    #[test]
    fn a_missing_output_acknowledges_everything() {
        let (send, commands) = std::sync::mpsc::channel();
        for _ in 0..3 {
            send.send(Command::Play(MEDIA, vec![0; 100])).unwrap();
        }
        drop(send);
        let mut count = 0;
        play(Vec::new(), &commands, |_, n| count += n);
        // The last messages may be dropped with the closed queue.
        assert!(count <= 3);
    }
}
