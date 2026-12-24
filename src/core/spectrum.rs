//! What the PC plays, as a few calm numbers for the wave on the dock.

use std::f32::consts::TAU;
use std::time::Duration;

/// How many parts the range of hearing has, from the lowest tones to the highest.
pub const BANDS: usize = 20;
pub type Bands = [f32; BANDS];

/// The loudness (RMS) below which nothing can be heard.
pub const SILENCE: f32 = 0.001;
/// How long it has to be silent until nobody has to listen any more.
const PATIENCE: Duration = Duration::from_millis(1500);
/// In Hz. Music has little outside of that.
const RANGE: (f32, f32) = (45.0, 12_000.0);
/// How many samples a look covers at 48 kHz. That is long enough for low tones, and
/// short enough for a beat.
const SIZE: usize = 2048;

/// In decibels: how far a part is below the strongest one when it does not move.
const DEPTH: f32 = 34.0;
/// Music has less energy in its high tones. This makes up for some of it, per part.
const TILT: f32 = 0.6;
/// The strongest part of the last seconds counts as full, but only down to here.
const FAINT: f32 = -48.0;
/// How quickly it is forgotten, in decibels per second.
const FORGET: f32 = 5.0;

/// How long the wave needs to follow, in seconds.
const RISE: f32 = 0.07;
const FALL: f32 = 0.26;
/// Less than this cannot be seen.
const STILL: f32 = 0.004;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    /// How strong each part is, from 0 to 1.
    pub bands: Bands,
    /// It has been silent for a while.
    pub is_over: bool,
}

/// What the wave on the dock follows.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Ripple {
    pub bands: Bands,
    /// How long the wave has been flowing, in seconds.
    pub time: f32,
}

impl Ripple {
    pub fn is_still(&self) -> bool {
        self.bands == [0.0; BANDS]
    }
}

/// What decides whether anybody listens.
#[derive(Debug, Clone, Copy)]
pub struct Stage {
    pub is_enabled: bool,
    /// The dock can be seen, on a display that is on.
    pub is_visible: bool,
    pub is_muted: bool,
    /// Windows saves the battery.
    pub saves_power: bool,
}

impl Stage {
    pub fn is_open(self) -> bool {
        self.is_enabled && self.is_visible && !self.is_muted && !self.saves_power
    }
}

/// Listens to a stream of samples.
pub struct Spectrum {
    rate: f32,
    /// The last samples, as a ring that begins at `next`.
    samples: Vec<f32>,
    next: usize,
    /// How many samples have come since the last look, and the sum of their squares.
    count: usize,
    energy: f32,
    silent_for: Duration,
    /// The strongest part of the last seconds, in decibels.
    loudest: f32,
    bands: Bands,
    /// Where each part begins among the results of the transform, and the end.
    edges: [usize; BANDS + 1],
    /// Fades the samples in and out, or their ends would sound like a click.
    window: Vec<f32>,
    turns: Vec<(f32, f32)>,
    re: Vec<f32>,
    im: Vec<f32>,
}

impl Spectrum {
    /// `rate` is the number of samples in a second.
    pub fn new(rate: f32) -> Self {
        // Always about the same time, so that the tones have the same distance.
        let times = (rate / 48_000.0).ceil().clamp(1.0, 8.0) as usize;
        let size = SIZE * times.next_power_of_two();
        let (low, high) = RANGE;
        let mut edges = [0; BANDS + 1];
        let mut least = 1;
        for (index, edge) in edges.iter_mut().enumerate() {
            let hertz = low * (high / low).powf(index as f32 / BANDS as f32);
            let bin = (hertz * size as f32 / rate).round() as usize;
            *edge = bin.clamp(least, size / 2);
            least = (*edge + 1).min(size / 2);
        }
        let hann = |index: usize| 0.5 - 0.5 * (TAU * index as f32 / size as f32).cos();
        Self {
            rate,
            samples: vec![0.0; size],
            next: 0,
            count: 0,
            energy: 0.0,
            silent_for: Duration::ZERO,
            loudest: FAINT,
            bands: [0.0; BANDS],
            edges,
            window: (0..size).map(hann).collect(),
            turns: turns_of(size),
            re: vec![0.0; size],
            im: vec![0.0; size],
        }
    }

    /// Takes what was played since the last look.
    pub fn hear(&mut self, samples: impl IntoIterator<Item = f32>) {
        for sample in samples {
            // More than 1 is distorted anyway.
            let sample = if sample.is_finite() {
                sample.clamp(-1.0, 1.0)
            } else {
                0.0
            };
            self.samples[self.next] = sample;
            self.next = (self.next + 1) % self.samples.len();
            self.count += 1;
            self.energy += sample * sample;
        }
    }

    /// Has to be called regularly. `elapsed` is the time since the last look.
    pub fn look(&mut self, elapsed: Duration) -> Look {
        let seconds = elapsed.as_secs_f32();
        if self.count == 0 {
            // A device without anything to play sends nothing.
            let missing = (seconds * self.rate) as usize;
            self.hear(std::iter::repeat_n(0.0, missing.min(self.samples.len())));
        }
        let loudness = (self.energy / self.count.max(1) as f32).sqrt();
        (self.count, self.energy) = (0, 0.0);
        let is_silent = loudness < SILENCE;
        self.silent_for = if is_silent {
            self.silent_for.saturating_add(elapsed)
        } else {
            Duration::ZERO
        };
        let wanted = if is_silent {
            [0.0; BANDS]
        } else {
            self.strengths(seconds)
        };
        for (band, wanted) in self.bands.iter_mut().zip(wanted) {
            let time = if wanted > *band { RISE } else { FALL };
            *band += (wanted - *band) * (1.0 - (-seconds / time).exp());
            if wanted == 0.0 && *band < STILL {
                *band = 0.0;
            }
        }
        Look {
            bands: self.bands,
            is_over: self.silent_for >= PATIENCE,
        }
    }

    /// How strong each part is right now.
    fn strengths(&mut self, seconds: f32) -> Bands {
        let size = self.samples.len();
        let (newer, older) = self.samples.split_at(self.next);
        let samples = older.iter().chain(newer).zip(&self.window);
        for (re, (sample, window)) in self.re.iter_mut().zip(samples) {
            *re = sample * window;
        }
        self.im.fill(0.0);
        transform(&mut self.re, &mut self.im, &self.turns);

        // A full tone has this energy, spread over a few neighbors by the window.
        let full = (size as f32 / 4.0).powi(2) * 1.5;
        let level = |index: usize| {
            let bins = self.edges[index]..self.edges[index + 1];
            let power = |bin: usize| self.re[bin].powi(2) + self.im[bin].powi(2);
            let power = bins.map(power).sum::<f32>() / full;
            10.0 * (power + 1e-9).log10() + TILT * index as f32
        };
        let levels: [f32; BANDS] = std::array::from_fn(level);
        let loudest = levels.into_iter().fold(FAINT, f32::max);
        self.loudest = loudest.max(self.loudest - FORGET * seconds);
        let floor = self.loudest - DEPTH;
        levels.map(|level| ((level - floor) / DEPTH).clamp(0.0, 1.0).powf(1.25))
    }
}

/// The Fourier transform, in place. The length is a power of two, and `turns` has half
/// as many entries, from `turns_of`.
fn transform(re: &mut [f32], im: &mut [f32], turns: &[(f32, f32)]) {
    let size = re.len();
    let unused = usize::BITS - size.trailing_zeros();
    for index in 0..size {
        let other = index.reverse_bits() >> unused;
        if index < other {
            re.swap(index, other);
            im.swap(index, other);
        }
    }
    let mut half = 1;
    while half < size {
        let stride = size / (2 * half);
        for start in (0..size).step_by(2 * half) {
            for index in 0..half {
                let (cos, sin) = turns[index * stride];
                let (a, b) = (start + index, start + index + half);
                let turned = (re[b] * cos - im[b] * sin, re[b] * sin + im[b] * cos);
                (re[b], im[b]) = (re[a] - turned.0, im[a] - turned.1);
                re[a] += turned.0;
                im[a] += turned.1;
            }
        }
        half *= 2;
    }
}

fn turns_of(size: usize) -> Vec<(f32, f32)> {
    let turn = |index: usize| {
        let (sin, cos) = (-TAU * index as f32 / size as f32).sin_cos();
        (cos, sin)
    };
    (0..size / 2).map(turn).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_millis(33);

    /// What a tone sounds like. It goes on where the last piece has ended.
    struct Tone {
        rate: f32,
        hertz: f32,
        volume: f32,
        at: usize,
    }

    impl Tone {
        fn new(rate: f32, hertz: f32, volume: f32) -> Self {
            Self {
                rate,
                hertz,
                volume,
                at: 0,
            }
        }

        fn frame(&mut self) -> Vec<f32> {
            let count = (self.rate * FRAME.as_secs_f32()) as usize;
            let begin = self.at;
            self.at += count;
            let turn = |index: usize| (index as f64 * f64::from(self.hertz / self.rate)).fract();
            let sample = |index: usize| (turn(index) as f32 * TAU).sin() * self.volume;
            (begin..begin + count).map(sample).collect()
        }
    }

    fn listen(spectrum: &mut Spectrum, tone: &mut Tone, frames: usize) -> Look {
        let mut look = spectrum.look(Duration::ZERO);
        for _ in 0..frames {
            spectrum.hear(tone.frame());
            look = spectrum.look(FRAME);
        }
        look
    }

    fn strongest(bands: &Bands) -> usize {
        let all = bands.iter().enumerate();
        all.max_by(|(_, a), (_, b)| a.total_cmp(b)).unwrap().0
    }

    #[test]
    fn the_transform_finds_the_tones_of_a_mixture() {
        const SIZE: usize = 256;
        let turns = turns_of(SIZE);
        let wave =
            |cycles: usize, index: usize| (TAU * (cycles * index) as f32 / SIZE as f32).sin();
        let mut re: Vec<f32> = (0..SIZE).map(|i| wave(5, i) + 0.5 * wave(40, i)).collect();
        let mut im = vec![0.0; SIZE];
        transform(&mut re, &mut im, &turns);
        for bin in 0..SIZE / 2 {
            let strength = re[bin].hypot(im[bin]) / (SIZE / 2) as f32;
            let expected = match bin {
                5 => 1.0,
                40 => 0.5,
                _ => 0.0,
            };
            assert!((strength - expected).abs() < 0.001, "{bin}: {strength}");
        }
        // A single click has all of them.
        let (mut re, mut im) = (vec![0.0; SIZE], vec![0.0; SIZE]);
        re[0] = 1.0;
        transform(&mut re, &mut im, &turns);
        assert!(re
            .iter()
            .zip(&im)
            .all(|(re, im)| (re - 1.0).abs() < 1e-5 && im.abs() < 1e-5));
    }

    /// Every sound card has another rate, and the wave looks the same on all of them.
    #[test]
    fn a_tone_moves_its_part_of_the_wave() {
        for rate in [44_100.0, 48_000.0, 96_000.0, 192_000.0] {
            let mut before = None;
            for hertz in [60.0, 150.0, 440.0, 1000.0, 3000.0, 9000.0] {
                let mut spectrum = Spectrum::new(rate);
                let look = listen(&mut spectrum, &mut Tone::new(rate, hertz, 0.3), 30);
                let place = strongest(&look.bands);
                let expected = (hertz / RANGE.0).ln() / (RANGE.1 / RANGE.0).ln() * BANDS as f32;
                let context = format!("{hertz} Hz at {rate}: {:?}", look.bands);
                assert!((place as f32 + 0.5 - expected).abs() <= 1.1, "{context}");
                assert!(look.bands[place] > 0.6, "{context}");
                assert!(before.is_none_or(|before| place > before), "{context}");
                before = Some(place);
                let far = (0..BANDS).filter(|band| band.abs_diff(place) > 5);
                assert!(
                    far.map(|band| look.bands[band]).all(|rest| rest < 0.15),
                    "{context}"
                );
            }
        }
    }

    /// Many people keep the slider of a player low.
    #[test]
    fn quiet_music_moves_the_wave_as_well() {
        let height = |volume: f32| {
            let mut spectrum = Spectrum::new(48_000.0);
            let look = listen(&mut spectrum, &mut Tone::new(48_000.0, 220.0, volume), 60);
            look.bands[strongest(&look.bands)]
        };
        let (loud, quiet) = (height(0.8), height(0.03));
        assert!(
            loud > 0.7 && (loud - quiet).abs() < 0.1,
            "{loud} and {quiet}"
        );
        let faint = height(0.003);
        assert!(
            faint < quiet && faint > 0.05,
            "but a whisper is no storm: {faint}"
        );
        assert_eq!(height(0.0005), 0.0, "nobody hears that");
    }

    #[test]
    fn silence_is_noticed_after_a_while_and_not_sooner() {
        let (mut spectrum, mut tone) = (Spectrum::new(48_000.0), Tone::new(48_000.0, 440.0, 0.3));
        assert!(!listen(&mut spectrum, &mut tone, 30).is_over);
        // The device sends zeros, or nothing at all.
        for sends_zeros in [true, false] {
            let mut silent = Duration::ZERO;
            loop {
                if sends_zeros {
                    spectrum.hear(vec![0.0; 1584]);
                }
                silent += FRAME;
                let look = spectrum.look(FRAME);
                assert_eq!(look.is_over, silent >= PATIENCE, "after {silent:?}");
                if look.is_over {
                    assert_eq!(look.bands, [0.0; BANDS], "the wave has come to rest");
                    break;
                }
            }
            assert!(!listen(&mut spectrum, &mut tone, 1).is_over, "it goes on");
        }
    }

    /// Water does not jump.
    #[test]
    fn the_wave_rises_quickly_and_falls_slowly() {
        let (mut spectrum, mut tone) = (Spectrum::new(48_000.0), Tone::new(48_000.0, 100.0, 0.5));
        let mut heights = vec![0.0];
        for _ in 0..30 {
            let look = listen(&mut spectrum, &mut tone, 1);
            heights.push(look.bands[strongest(&look.bands)]);
        }
        let top = *heights.last().unwrap();
        let rise = heights.iter().position(|h| *h > 0.8 * top).unwrap();
        let mut falling = vec![top];
        for _ in 0..30 {
            let look = spectrum.look(FRAME);
            falling.push(look.bands[strongest(&look.bands)]);
        }
        let fall = falling.iter().position(|h| *h < 0.2 * top).unwrap();
        assert!((2..=8).contains(&rise), "{rise} frames: {heights:?}");
        assert!(fall > rise && fall <= 20, "{fall} frames: {falling:?}");
        for pair in heights.windows(2).chain(falling.windows(2)) {
            assert!((pair[1] - pair[0]).abs() < 0.45, "{pair:?}");
        }
        assert!(falling.windows(2).all(|pair| pair[1] <= pair[0]));
    }

    /// Otherwise there is no thread, no stream and no frame.
    #[test]
    fn nobody_listens_for_a_wave_that_nobody_sees() {
        let open = Stage {
            is_enabled: true,
            is_visible: true,
            is_muted: false,
            saves_power: false,
        };
        assert!(open.is_open());
        for closed in [
            Stage {
                is_enabled: false,
                ..open
            },
            Stage {
                is_visible: false,
                ..open
            },
            Stage {
                is_muted: true,
                ..open
            },
            Stage {
                saves_power: true,
                ..open
            },
        ] {
            assert!(!closed.is_open(), "{closed:?}");
        }
    }

    #[test]
    fn a_broken_stream_does_not_break_the_wave() {
        let mut spectrum = Spectrum::new(48_000.0);
        for sample in [f32::NAN, f32::INFINITY, f32::MAX, -9.0] {
            spectrum.hear(vec![sample; 700]);
            let bands = spectrum.look(FRAME).bands;
            assert!(
                bands.iter().all(|band| (0.0..=1.0).contains(band)),
                "{bands:?}"
            );
        }
        let look = listen(&mut spectrum, &mut Tone::new(48_000.0, 440.0, 0.3), 90);
        assert!(look.bands.iter().all(|band| (0.0..=1.0).contains(band)));
        assert!(look.bands[strongest(&look.bands)] > 0.6, "{:?}", look.bands);
    }
}
