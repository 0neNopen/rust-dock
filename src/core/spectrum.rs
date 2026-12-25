//! What the PC plays, as a few numbers for the wave on the dock: how loud it is, which
//! tones it has, and when the drum beats.

use std::f32::consts::TAU;
use std::ops::Range;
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

/// The loudness (RMS, in decibels) at which the wave begins to rise, and at which it is
/// as high as it gets without a drum. Many sound drivers make soft music louder and loud
/// music softer, so what comes from them has less of a range than the song itself.
const LOUDNESS: (f32, f32) = (-54.0, -13.0);
/// Ten decibels more are about twice as loud. A straight line would make soft music as
/// high as loud music, and the full truth would hide it.
const CURVE: f32 = 1.6;

/// In decibels: how far a part is below the strongest one when it does not move.
const DEPTH: f32 = 32.0;
/// How much the strong parts stand out from the others.
const CONTRAST: f32 = 1.4;
/// Music has less energy in its high tones. This makes up for some of it, per part.
const TILT: f32 = 0.9;
/// The strongest part of the last seconds is the measure for the others. How quickly it
/// is forgotten, in decibels per second.
const FORGET: f32 = 6.0;

/// Where drums are, in Hz.
const DRUMS: (f32, f32) = (45.0, 180.0);
/// How much of the height the tones get, and what a beat adds to that: at the lowest
/// tone, and at the highest one.
const TONES: f32 = 0.62;
const BEAT: (f32, f32) = (0.62, 0.44);

/// How long the wave needs to follow, in seconds.
const RISE: f32 = 0.03;
const FALL: f32 = 0.16;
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

/// How high music of this loudness lifts the wave, from 0 to 1.
fn volume(loudness: f32) -> f32 {
    let (least, most) = LOUDNESS;
    let decibels = 20.0 * loudness.max(1e-6).log10();
    let share = (decibels - least) / (most - least);
    share.clamp(0.0, 1.0).powf(CURVE)
}

/// Hears the beat: low tones that are suddenly stronger than a moment ago. A bass that
/// goes on is none.
#[derive(Default)]
struct Drum {
    /// How strong each low tone was at the last look.
    before: Vec<f32>,
    /// How much stronger they usually get from one look to the next.
    usual: f32,
    /// All low tones together, at the strongest beat of the last seconds.
    strongest: f32,
    /// How much of the last beat is left, from 0 to 1.
    beat: f32,
}

impl Drum {
    /// Of what gets stronger, only this much more than usual is a beat.
    const MORE: f32 = 1.5;
    /// Compared with the strongest beat: where a weak one begins, and how much more a
    /// full one has.
    const WEAK: f32 = 0.08;
    const FULL: f32 = 0.34;
    /// Low tones that are much weaker than all others do not move much. Compared with
    /// the loudness.
    const HUM: f32 = 0.5;
    /// In seconds.
    const MEMORY: f32 = 1.2;
    const FADE: f32 = 0.07;

    fn hear(&mut self, tones: impl Iterator<Item = f32>, loudness: f32, seconds: f32) -> f32 {
        let (mut rise, mut sum) = (0.0, 0.0);
        for (index, tone) in tones.enumerate() {
            if index == self.before.len() {
                self.before.push(0.0);
            }
            let before = std::mem::replace(&mut self.before[index], tone);
            rise += (tone - before).max(0.0);
            sum += tone;
        }
        let kept = (-seconds / Self::MEMORY).exp();
        self.strongest = sum.max(self.strongest * kept);
        let more = rise - Self::MORE * self.usual;
        self.usual = rise + (self.usual - rise) * kept;
        let beat = more / self.strongest.max(Self::HUM * loudness).max(1e-6);
        let beat = ((beat - Self::WEAK) / Self::FULL).clamp(0.0, 1.0);
        self.beat = beat.max(self.beat * (-seconds / Self::FADE).exp());
        self.beat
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
    drum: Drum,
    bands: Bands,
    /// Where each part begins among the results of the transform, and the end.
    edges: [usize; BANDS + 1],
    /// The results for `DRUMS`.
    drums: Range<usize>,
    /// Fades the samples in and out, or their ends would sound like a click. The newest
    /// ones count more, so that a beat is noticed early.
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
        // Two halves of a Hann window, of which the first one is three times as long.
        let top = size * 3 / 4;
        let fade = |index: usize, length: usize| {
            0.5 - 0.5 * (0.5 * TAU * index as f32 / length as f32).cos()
        };
        let window = |index: usize| match index {
            _ if index < top => fade(index, top),
            _ => fade(size - index, size - top),
        };
        let bin = |hertz: f32| (hertz * size as f32 / rate).round() as usize;
        let first = bin(DRUMS.0).clamp(1, size / 4);
        Self {
            rate,
            samples: vec![0.0; size],
            next: 0,
            count: 0,
            energy: 0.0,
            silent_for: Duration::ZERO,
            loudest: f32::MIN,
            drum: Drum::default(),
            bands: [0.0; BANDS],
            edges,
            drums: first..bin(DRUMS.1).clamp(first + 1, size / 2),
            window: (0..size).map(window).collect(),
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
            self.drum = Drum::default(); // Whatever comes next is a beat.
            [0.0; BANDS]
        } else {
            self.strengths(loudness, seconds)
        };
        for (height, wanted) in self.bands.iter_mut().zip(wanted) {
            let time = if wanted > *height { RISE } else { FALL };
            *height += (wanted - *height) * (1.0 - (-seconds / time).exp());
            if wanted == 0.0 && *height < STILL {
                *height = 0.0;
            }
        }
        let is_over = self.silent_for >= PATIENCE;
        if is_over {
            self.bands = [0.0; BANDS];
        }
        Look {
            bands: self.bands,
            is_over,
        }
    }

    /// How strong each part is right now.
    fn strengths(&mut self, loudness: f32, seconds: f32) -> Bands {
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
        let (re, im) = (&self.re, &self.im);
        let power = |bin: usize| (re[bin].powi(2) + im[bin].powi(2)) / full;
        let level = |index: usize| {
            let power: f32 = (self.edges[index]..self.edges[index + 1]).map(power).sum();
            10.0 * (power + 1e-9).log10() + TILT * index as f32
        };
        let levels: [f32; BANDS] = std::array::from_fn(level);
        let loudest = levels.into_iter().fold(f32::MIN, f32::max);
        self.loudest = loudest.max(self.loudest - FORGET * seconds);
        let floor = self.loudest - DEPTH;

        let drums = self.drums.clone().map(|bin| power(bin).sqrt());
        let beat = self.drum.hear(drums, loudness, seconds);
        // The tones only tell the shape. How high all of it is, depends on the loudness.
        let volume = volume(loudness);
        std::array::from_fn(|index| {
            let share = ((levels[index] - floor) / DEPTH).clamp(0.0, 1.0);
            let place = index as f32 / (BANDS - 1) as f32;
            let reach = BEAT.0 + (BEAT.1 - BEAT.0) * place;
            (volume * (TONES * share.powf(CONTRAST) + reach * beat)).min(1.0)
        })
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

    /// A soft song stays a low wave for as long as it lasts, and does not grow to the
    /// height of a loud one.
    #[test]
    fn loud_music_moves_the_wave_more_than_quiet_music() {
        let height = |decibels: f32| {
            let volume = 2.0_f32.sqrt() * 10.0_f32.powf(decibels / 20.0);
            let mut spectrum = Spectrum::new(48_000.0);
            let look = listen(&mut spectrum, &mut Tone::new(48_000.0, 220.0, volume), 90);
            look.bands[strongest(&look.bands)]
        };
        let heights = [-12.0, -22.0, -32.0, -42.0].map(height);
        for pair in heights.windows(2) {
            assert!(pair[0] > 1.35 * pair[1], "ten decibels less: {heights:?}");
        }
        assert!(heights[0] > 0.6, "{heights:?}");
        assert!(heights[2] > 0.15, "a soft song can be seen: {heights:?}");
        assert!(
            (height(-3.0) - heights[0]).abs() < 0.02,
            "no more than all of it"
        );
        assert_eq!(height(-64.0), 0.0, "nobody hears that");
    }

    /// A pad that goes on, and a drum below it twice a second.
    fn song(frame: usize, drum: f32, pad: f32) -> Vec<f32> {
        const COUNT: usize = 1584; // 33 ms at 48 kHz.
        let sample = |index: usize| {
            let time = (frame * COUNT + index) as f32 / 48_000.0;
            let since = time % 0.5;
            let kick = (TAU * (52.0 * since + 1.6 * (1.0 - (-since * 30.0).exp()))).sin();
            let chord = [330.0, 415.0, 1240.0].map(|hertz: f32| (TAU * hertz * time).sin());
            drum * kick * (-since * 14.0).exp() + pad * chord.iter().sum::<f32>()
        };
        (0..COUNT).map(sample).collect()
    }

    /// The wave during a song, after it has begun.
    fn heights(frames: usize, drum: f32, pad: f32) -> Vec<Look> {
        let mut spectrum = Spectrum::new(48_000.0);
        let look = |frame: usize| {
            spectrum.hear(song(frame, drum, pad));
            spectrum.look(FRAME)
        };
        (0..60 + frames).map(look).skip(60).collect()
    }

    fn range(looks: &[Look], band: usize) -> (f32, f32) {
        let heights = looks.iter().map(|look| look.bands[band]);
        let least = heights.clone().fold(1.0, f32::min);
        (least, heights.fold(0.0, f32::max))
    }

    #[test]
    fn every_beat_of_the_drum_makes_the_wave_jump() {
        let looks = heights(90, 0.7, 0.05);
        let low: Vec<f32> = looks.iter().map(|look| look.bands[1]).collect();
        // Six beats in three seconds: each one is up within three frames.
        let jumps = low.windows(4).filter(|part| part[3] - part[0] > 0.3);
        assert!(jumps.count() >= 6, "{low:?}");
        let (least, most) = range(&looks, 1);
        assert!(most > 0.75 && least < 0.4 * most, "{least} to {most}");
        // The whole wave feels it, also where the drum has no tone of its own.
        let (least, most) = range(&looks, BANDS - 2);
        assert!(most - least > 0.08, "{least} to {most}");
    }

    /// It beats in soft music as well, but not as high.
    #[test]
    fn a_soft_drum_beats_softly() {
        let (loud, soft) = (heights(90, 0.7, 0.05), heights(90, 0.035, 0.0025));
        let swing = |looks: &[Look]| {
            let (least, most) = range(looks, 1);
            most - least
        };
        let (loud, soft) = (swing(&loud), swing(&soft));
        assert!(loud > 1.8 * soft && soft > 0.12, "{loud} and {soft}");
    }

    /// The wave stands still while nothing changes. It never moves on its own.
    #[test]
    fn a_tone_that_goes_on_is_no_beat() {
        for hertz in [60.0, 110.0, 330.0] {
            let mut spectrum = Spectrum::new(48_000.0);
            let mut tone = Tone::new(48_000.0, hertz, 0.4);
            listen(&mut spectrum, &mut tone, 60);
            let look = |_| {
                spectrum.hear(tone.frame());
                spectrum.look(FRAME)
            };
            let looks: Vec<Look> = (0..60).map(look).collect();
            let place = strongest(&looks[0].bands);
            let (least, most) = range(&looks, place);
            assert!(most - least < 0.05, "{hertz} Hz: {least} to {most}");
        }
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

    /// It is up together with the beat that one hears, and then falls like water.
    #[test]
    fn the_wave_rises_at_once_and_falls_softly() {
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
        assert!(rise <= 3, "{rise} frames: {heights:?}");
        assert!((5..=12).contains(&fall), "{fall} frames: {falling:?}");
        assert!(falling.windows(2).all(|pair| pair[1] <= pair[0]));
        // Not even a frame that comes late makes it fall like a stone.
        let steps = falling.windows(2).map(|pair| pair[0] - pair[1]);
        assert!(steps.fold(0.0, f32::max) < 0.35, "{falling:?}");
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
            let look = spectrum.look(FRAME);
            let mut all = look.bands.iter();
            assert!(all.all(|band| (0.0..=1.0).contains(band)), "{look:?}");
        }
        let look = listen(&mut spectrum, &mut Tone::new(48_000.0, 440.0, 0.3), 90);
        assert!(look.bands.iter().all(|band| (0.0..=1.0).contains(band)));
        assert!(look.bands[strongest(&look.bands)] > 0.6, "{:?}", look.bands);
    }
}
