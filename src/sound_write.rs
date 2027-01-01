//! Write sounds as the game has them, in its simple codec: EA's
//! XAS, where each sample is a small step from a guess.
use crate::{Error, Result};

pub const RATE: u32 = 48_000;
/// The game's own voices have two, which are the same.
const CHANNELS: usize = 2;
const CODEC: u8 = 4;
const VERSION: u8 = 1;
/// Streamed from a chunk, in the two highest bits of a length.
const STREAMED: u32 = 1 << 30;
const LENGTH_LIMIT: usize = 0x1fff_ffff;

const HEAD: u8 = 0x48;
const DATA: u8 = 0x44;
const END: [u8; 4] = [0x45, 0, 0, 4];
/// A frame has this many samples of a channel, in four groups
/// that each start with two whole ones.
const FRAME: usize = 128;
const FRAME_SIZE: usize = 0x4c;
const GROUPS: usize = 4;
const GROUP: usize = FRAME / GROUPS;
const ROWS: usize = (GROUP - 2) / 2;
/// Frames in a block, as in the game's own.
const BLOCK: usize = 76;
/// How a sample is guessed from the two before it, in 256ths.
const GUESSES: [[i32; 2]; 4] = [[0, 0], [240, 0], [460, -208], [392, -220]];
const SHIFTS: i32 = 13;

/// One channel of a recording.
pub struct Recording {
    pub samples: Vec<i16>,
}

impl Recording {
    /// A WAV file of 16 bits with one channel at 48 kHz.
    pub fn from_wav(data: &[u8]) -> Result<Recording> {
        let wrong = || Error::new(format!("a recording has to be a WAV file of 16 bits, with one channel at {RATE} Hz"));
        if data.get(..4) != Some(b"RIFF") || data.get(8..12) != Some(b"WAVE") {
            return Err(wrong());
        }
        let (mut at, mut is_right) = (12, false);
        while let Some(head) = data.get(at..at + 8) {
            let size = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
            let body = at + 8..at.saturating_add(8).saturating_add(size).min(data.len());
            match &head[..4] {
                b"fmt " => {
                    let format = data.get(body.clone()).filter(|format| format.len() >= 16).ok_or_else(wrong)?;
                    let half = |at: usize| u16::from_le_bytes([format[at], format[at + 1]]);
                    let rate = u32::from_le_bytes([format[4], format[5], format[6], format[7]]);
                    is_right = [1, 0xfffe].contains(&half(0)) && half(2) == 1 && rate == RATE && half(14) == 16;
                }
                b"data" if is_right => {
                    let samples: Vec<i16> = data[body].as_chunks().0.iter().map(|pair: &[u8; 2]| i16::from_le_bytes(*pair)).collect();
                    if samples.is_empty() || samples.len() > LENGTH_LIMIT {
                        return Err(Error::new("a recording is empty or too long"));
                    }
                    return Ok(Recording { samples });
                }
                _ => {}
            }
            // parts start at even places
            at = body.end + size % 2;
        }
        Err(wrong())
    }

    pub fn seconds(&self) -> f32 {
        self.samples.len() as f32 / RATE as f32
    }

    /// The stream that a chunk of the game holds.
    pub fn stream(&self) -> Vec<u8> {
        let mut out = vec![HEAD, 0, 0, 12];
        out.extend([VERSION << 4 | CODEC, (CHANNELS as u8 - 1) << 2]);
        out.extend((RATE as u16).to_be_bytes());
        out.extend((STREAMED | self.samples.len() as u32).to_be_bytes());
        for block in self.samples.chunks(BLOCK * FRAME) {
            let frames = block.chunks(FRAME).flat_map(|samples| std::iter::repeat_n(frame(samples), CHANNELS).flatten());
            let frames: Vec<u8> = frames.collect();
            let size = (8 + frames.len() as u32).to_be_bytes();
            out.extend([DATA, size[1], size[2], size[3]]);
            out.extend((block.len() as u32).to_be_bytes());
            out.extend(frames);
        }
        out.extend(END);
        out
    }
}

/// A group with one guess and one step size, and its mistakes.
struct Attempt {
    error: i64,
    guess: usize,
    shift: i32,
    steps: [i32; GROUP - 2],
}

fn frame(samples: &[i16]) -> [u8; FRAME_SIZE] {
    let mut whole = [0; FRAME];
    whole[..samples.len()].copy_from_slice(samples);
    let mut out = [0; FRAME_SIZE];
    for (number, group) in whole.chunks_exact(GROUP).enumerate() {
        // the head takes the lowest bits of the first two
        let start = [group[0], group[1]].map(|sample| (i32::from(sample) + 8).min(0x7ff0) & !0xf);
        let attempts = (0..GUESSES.len()).flat_map(|guess| (0..SHIFTS).map(move |shift| (guess, shift)));
        let best = attempts.map(|(guess, shift)| attempt(group, start, guess, shift)).min_by_key(|attempt| attempt.error);
        let Some(best) = best else { continue };
        let head = (start[0] as u32 & 0xfff0) | best.guess as u32 | (start[1] as u32 & 0xfff0) << 16 | (best.shift as u32) << 16;
        out[4 * number..][..4].copy_from_slice(&head.to_le_bytes());
        for row in 0..ROWS {
            let [high, low] = [best.steps[2 * row], best.steps[2 * row + 1]].map(|step| step as u8 & 0xf);
            out[4 * GROUPS + GROUPS * row + number] = high << 4 | low;
        }
    }
    out
}

fn attempt(group: &[i16], start: [i32; 2], guess: usize, shift: i32) -> Attempt {
    let [first, second] = GUESSES[guess];
    let (mut before, mut last) = (start[0], start[1]);
    let mut out = Attempt { error: 0, guess, shift, steps: [0; GROUP - 2] };
    for (sample, step) in group[2..].iter().zip(&mut out.steps) {
        let sample = i32::from(*sample);
        let guessed = last * first + before * second;
        // a step is a multiple of this, in 256ths
        let size = 1 << (20 - shift);
        *step = ((sample * 256 - guessed + size / 2).div_euclid(size)).clamp(-8, 7);
        let heard = ((*step * size + guessed + 128) >> 8).clamp(-0x8000, 0x7fff);
        out.error += i64::from(sample - heard).pow(2);
        (before, last) = (last, heard);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As the game's engine plays it, written from its format.
    fn heard(stream: &[u8]) -> Vec<i32> {
        let (mut out, mut at) = (Vec::new(), 12);
        while stream[at] == DATA {
            let size = u32::from_be_bytes([0, stream[at + 1], stream[at + 2], stream[at + 3]]) as usize;
            let count = u32::from_be_bytes(stream[at + 4..at + 8].try_into().unwrap()) as usize;
            let mut block = Vec::new();
            for both in stream[at + 8..at + size].chunks_exact(CHANNELS * FRAME_SIZE) {
                assert_eq!(both[..FRAME_SIZE], both[FRAME_SIZE..], "both channels are the same");
                for group in 0..GROUPS {
                    let head = u32::from_le_bytes(both[4 * group..][..4].try_into().unwrap());
                    let ([first, second], shift) = (GUESSES[(head & 0xf) as usize], head >> 16 & 0xf);
                    let mut before = i32::from((head & 0xfff0) as u16 as i16);
                    let mut last = i32::from((head >> 16 & 0xfff0) as u16 as i16);
                    block.extend([before, last]);
                    for row in 0..ROWS {
                        let byte = both[16 + 4 * row + group];
                        for step in [byte >> 4, byte & 0xf] {
                            let step = i32::from((step << 4) as i8 >> 4);
                            let sample = ((step << 20 >> shift) + last * first + before * second + 128 >> 8).clamp(-0x8000, 0x7fff);
                            block.push(sample);
                            (before, last) = (last, sample);
                        }
                    }
                }
            }
            out.extend(&block[..count]);
            at += size;
        }
        assert_eq!(stream[at..], END);
        out
    }

    fn wav(rate: u32, channels: u16, samples: &[i16]) -> Vec<u8> {
        let data: Vec<u8> = samples.iter().flat_map(|sample| sample.to_le_bytes()).collect();
        let format = [1u16.to_le_bytes(), channels.to_le_bytes()].concat();
        [
            b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0".as_slice(), &format, &rate.to_le_bytes(), &(rate * 2).to_le_bytes(), &[2, 0, 16, 0],
            b"data", &(data.len() as u32).to_le_bytes(), &data,
        ].concat()
    }

    #[test]
    fn a_recording_sounds_the_same_in_the_games_codec() {
        let tone = |i: usize| { let t = i as f32 / RATE as f32; (9000.0 * (t * 2400.0).sin() + 5000.0 * (t * 9100.0).sin()) as i16 };
        let samples: Vec<i16> = (0..30_011).map(tone).collect();
        let recording = Recording::from_wav(&wav(RATE, 1, &samples)).unwrap();
        let heard = heard(&recording.stream());
        assert_eq!(heard.len(), samples.len());
        let power = |values: &mut dyn Iterator<Item = f64>| values.map(|value| value * value).sum::<f64>();
        let loud = power(&mut samples.iter().map(|&s| f64::from(s)));
        let wrong = power(&mut samples.iter().zip(&heard).map(|(&s, &h)| f64::from(i32::from(s) - h)));
        let decibels = 10.0 * (loud / wrong).log10();
        assert!(decibels > 35.0, "{decibels} dB above its mistakes");
    }

    #[test]
    fn the_loudest_samples_do_not_turn_over() {
        let samples: Vec<i16> = (0..512).map(|i| if i / 40 % 2 == 0 { i16::MAX } else { i16::MIN }).collect();
        let heard = heard(&Recording { samples: samples.clone() }.stream());
        assert!(samples.iter().zip(&heard).all(|(&s, &h)| (i32::from(s) - h).abs() < 9000));
    }

    #[test]
    fn other_recordings_are_an_error() {
        for data in [wav(44_100, 1, &[1; 8]), wav(RATE, 2, &[1; 8]), wav(RATE, 1, &[]), b"ID3 no WAV".to_vec()] {
            assert!(Recording::from_wav(&data).is_err());
        }
    }
}
