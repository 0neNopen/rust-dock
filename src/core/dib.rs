//! A picture as it lies on the clipboard: a header, sometimes a table of colors, and rows
//! of pixels.
//!
//! Another app has written it. So nothing in the header is believed before it is checked.

/// The headers of `CF_DIB` and `CF_DIBV5`. There are some lengths between them.
const HEADER: usize = 40;
pub const HEADER_V5: usize = 124;

/// `biCompression`: ordinary pixels, or pixels whose channels are described by masks.
const RGB: u32 = 0;
const BIT_FIELDS: u32 = 3;

/// More pixels in a row or in a column are a mistake, or an attack.
const LONGEST: u32 = 32_767;
/// A pixel of a thumbnail is the average of at most so many of the picture, squared.
const SAMPLES: u32 = 8;
/// A long thin picture is not shrunk to a thread. It loses its end instead. As a share of
/// the height of the thumbnail.
const THINNEST: f32 = 0.44;

/// Blue, green, red and alpha, each multiplied with alpha.
type Pixel = [u8; 4];

/// A small picture, ready to be drawn.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Thumbnail {
    pub width: u32,
    pub height: u32,
    /// Four bytes for each pixel: blue, green, red and alpha, multiplied with alpha.
    pub bgra: Vec<u8>,
}

/// Where one channel is in a pixel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Channel {
    mask: u32,
    shift: u32,
    most: u32,
}

impl Channel {
    fn new(mask: u32) -> Self {
        let shift = mask.trailing_zeros() % 32;
        Self {
            mask,
            shift,
            most: mask >> shift,
        }
    }

    /// From 0 to 255.
    fn of(self, pixel: u32) -> u8 {
        let value = u64::from((pixel & self.mask) >> self.shift);
        let most = u64::from(self.most.max(1));
        ((value * 255 + most / 2) / most) as u8
    }
}

/// A picture that was checked. Its pixels can be read without any surprise.
#[derive(Debug, Clone, Copy)]
pub struct Dib<'a> {
    pub width: u32,
    pub height: u32,
    bits: u32,
    /// The upper row comes first in memory. Usually, it is the last one.
    is_top_down: bool,
    /// Bytes from one row to the next.
    stride: usize,
    /// Red, green, blue and alpha of a pixel with 16 or 32 bits.
    channels: [Channel; 4],
    /// Four bytes for each color of a picture that has only a few.
    colors: &'a [u8],
    rows: &'a [u8],
    /// How many bytes belong to all of it.
    length: usize,
}

fn number(bytes: &[u8], at: usize) -> Option<u32> {
    let bytes = bytes.get(at..at + 4)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

fn stride_of(width: u32, bits: u32) -> usize {
    (width as usize * bits as usize).div_ceil(32) * 4
}

/// The header of an ordinary picture whose last row comes first, with room for all of its
/// pixels. One with alpha gets the longest header, because the others have no place for
/// what that channel means.
fn header(width: u32, height: u32, has_alpha: bool) -> Vec<u8> {
    const SRGB: u32 = 0x7352_4742;
    const FOR_PICTURES: u32 = 4;
    let (length, bits, form) = if has_alpha {
        (HEADER_V5, 32, BIT_FIELDS)
    } else {
        (HEADER, 24, RGB)
    };
    let one_plane = 1 | bits << 16;
    let size = stride_of(width, bits) * height as usize;
    let mut bytes = Vec::with_capacity(length + size);
    for value in [length as u32, width, height, one_plane, form, size as u32] {
        bytes.extend(value.to_le_bytes());
    }
    bytes.resize(HEADER, 0);
    if has_alpha {
        let channels = [0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0xFF00_0000];
        for value in channels.into_iter().chain([SRGB]) {
            bytes.extend(value.to_le_bytes());
        }
        bytes.resize(HEADER_V5 - 16, 0);
        bytes.extend(FOR_PICTURES.to_le_bytes());
        bytes.resize(HEADER_V5, 0);
    }
    bytes
}

/// Makes a picture for the clipboard out of its rows, from the upper one on: blue, green
/// and red of each pixel, and alpha if it has that. `None` if some of it is missing.
pub fn from_rows((width, height): (u32, u32), has_alpha: bool, rows: &[u8]) -> Option<Vec<u8>> {
    let bits = if has_alpha { 32 } else { 24 };
    let row = width as usize * bits as usize / 8;
    let is_whole = row > 0 && row.checked_mul(height as usize) == Some(rows.len());
    let is_possible = is_whole && width <= LONGEST && height <= LONGEST;
    if !is_possible {
        return None;
    }
    let mut bytes = header(width, height, has_alpha);
    let start = bytes.len();
    for row in rows.chunks_exact(row).rev() {
        bytes.extend(row);
        bytes.resize(start + (bytes.len() - start).next_multiple_of(4), 0);
    }
    Some(bytes)
}

impl<'a> Dib<'a> {
    /// `None` if it is broken, or in a form that no app of today uses.
    pub fn parse(bytes: &'a [u8]) -> Option<Self> {
        let header = number(bytes, 0)? as usize;
        if !(HEADER..=HEADER_V5).contains(&header) || bytes.len() < header {
            return None;
        }
        let width = number(bytes, 4)?;
        let signed_height = number(bytes, 8)? as i32;
        let height = signed_height.unsigned_abs();
        let is_possible = |length: u32| (1..=LONGEST).contains(&length);
        if !is_possible(width) || !is_possible(height) {
            return None;
        }
        let bits = number(bytes, 12)? >> 16;
        let has_masks = match (number(bytes, 16)?, bits) {
            (RGB, 1 | 4 | 8 | 16 | 24 | 32) => false,
            (BIT_FIELDS, 16 | 32) => true,
            _ => return None,
        };
        // Behind the shortest header, they follow it. Otherwise, they are a part of it.
        let mask = |index: usize| number(bytes, HEADER + 4 * index);
        let own_masks = if has_masks && header < HEADER + 12 {
            12
        } else {
            0
        };
        let [red, green, blue] = match (has_masks, bits) {
            (true, _) => [mask(0)?, mask(1)?, mask(2)?],
            (false, 16) => [0x7C00, 0x03E0, 0x001F],
            (false, _) => [0x00FF_0000, 0x0000_FF00, 0x0000_00FF],
        };
        let alpha = if bits == 32 && header >= HEADER + 16 {
            mask(3)?
        } else {
            0
        };

        let used = number(bytes, 32)? as usize;
        let colors = match bits {
            1 | 4 | 8 if used == 0 => 1 << bits,
            1 | 4 | 8 => used.min(1 << bits),
            // Some recommend colors for old displays there.
            _ => used,
        };
        let table = header + own_masks;
        let first = table.checked_add(colors.checked_mul(4)?)?;
        let stride = stride_of(width, bits);
        let last = first.checked_add(stride.checked_mul(height as usize)?)?;
        Some(Self {
            width,
            height,
            bits,
            is_top_down: signed_height < 0,
            stride,
            channels: [red, green, blue, alpha].map(Channel::new),
            colors: bytes.get(table..first)?,
            rows: bytes.get(first..last)?,
            length: last.max(profile_end(bytes, header)?),
        })
    }

    /// How many bytes belong to it. There may be more in the same block of memory.
    pub fn length(&self) -> usize {
        self.length
    }

    /// The bytes of a pixel, without alpha. The upper row is number 0.
    fn at(&self, x: u32, y: u32) -> (Pixel, u8) {
        let y = if self.is_top_down {
            y
        } else {
            self.height - 1 - y
        };
        let row = &self.rows[y as usize * self.stride..][..self.stride];
        let x = x as usize;
        let value = match self.bits {
            32 => u32::from_le_bytes([row[4 * x], row[4 * x + 1], row[4 * x + 2], row[4 * x + 3]]),
            16 => u32::from(row[2 * x]) | u32::from(row[2 * x + 1]) << 8,
            24 => return ([row[3 * x], row[3 * x + 1], row[3 * x + 2], 255], 255),
            bits => {
                let bits = bits as usize;
                let byte = row[x * bits / 8];
                let shift = 8 - bits - x * bits % 8;
                let index = usize::from(byte >> shift) & ((1 << bits) - 1);
                // A color that is not in the table is black, as in Windows.
                let color = self.colors.get(4 * index..4 * index + 3);
                let [b, g, r] = color.map_or([0; 3], |color| [color[0], color[1], color[2]]);
                return ([b, g, r, 255], 255);
            }
        };
        let [r, g, b, a] = self.channels.map(|channel| channel.of(value));
        ([b, g, r, 255], a)
    }

    /// Whether some of it is transparent. Many apps leave a channel for that, and forget to
    /// fill it: then all of the picture would be invisible.
    pub fn is_transparent(&self) -> bool {
        if self.channels[3].mask == 0 {
            return false;
        }
        let mut pixels = self.rows.chunks_exact(4);
        let alpha = |pixel: &[u8]| {
            let pixel = u32::from_le_bytes([pixel[0], pixel[1], pixel[2], pixel[3]]);
            self.channels[3].of(pixel)
        };
        let Some(first) = pixels.next().map(alpha) else {
            return false;
        };
        let all_alike = pixels.all(|pixel| alpha(pixel) == first);
        !(all_alike && (first == 0 || first == 255))
    }

    /// The same picture with three bytes for each pixel instead of four. `None` if that
    /// would lose anything.
    pub fn without_alpha(&self) -> Option<Vec<u8>> {
        if self.bits != 32 || self.is_transparent() {
            return None;
        }
        let mut bytes = header(self.width, self.height, false);
        for y in (0..self.height).rev() {
            self.add_row(y, false, &mut bytes);
            bytes.resize(bytes.len().next_multiple_of(4), 0);
        }
        Some(bytes)
    }

    /// Adds the pixels of a row to `bytes`, as `from_rows` takes them. The upper row is
    /// number 0.
    pub fn add_row(&self, y: u32, has_alpha: bool, bytes: &mut Vec<u8>) {
        for x in 0..self.width {
            let ([b, g, r, _], alpha) = self.at(x, y);
            bytes.extend([b, g, r]);
            bytes.extend(has_alpha.then_some(alpha));
        }
    }

    /// Tells this picture from others. It is the same number in every form that shows the
    /// same.
    pub fn print(&self) -> u64 {
        const PRIME: u64 = 0x0000_0100_0000_01B3;
        let has_alpha = self.is_transparent();
        let mix = |print: u64, value: u32| (print ^ u64::from(value)).wrapping_mul(PRIME);
        let mut print = mix(mix(0xCBF2_9CE4_8422_2325, self.width), self.height);
        for y in 0..self.height {
            for x in 0..self.width {
                let ([b, g, r, _], alpha) = self.at(x, y);
                let alpha = if has_alpha { alpha } else { 255 };
                print = mix(print, u32::from_le_bytes([b, g, r, alpha]));
            }
        }
        print
    }

    /// Shrinks it until it fits into `room`. It never gets larger.
    pub fn thumbnail(&self, room: (u32, u32)) -> Thumbnail {
        let (size, shown) = fit((self.width, self.height), room);
        let has_alpha = self.is_transparent();
        let mut bgra = Vec::with_capacity(size.0 as usize * size.1 as usize * 4);
        for y in 0..size.1 {
            for x in 0..size.0 {
                let columns = samples(x, size.0, shown.0);
                let rows = samples(y, size.1, shown.1);
                bgra.extend(self.average(columns, rows, has_alpha));
            }
        }
        Thumbnail {
            width: size.0,
            height: size.1,
            bgra,
        }
    }

    fn average(
        &self,
        columns: impl Iterator<Item = u32> + Clone,
        rows: impl Iterator<Item = u32>,
        has_alpha: bool,
    ) -> Pixel {
        let (mut sum, mut count) = ([0_u32; 4], 0);
        for y in rows {
            for x in columns.clone() {
                let (pixel, alpha) = self.at(x, y);
                let alpha = if has_alpha { u32::from(alpha) } else { 255 };
                for (sum, channel) in sum.iter_mut().zip(pixel) {
                    *sum += (u32::from(channel) * alpha + 127) / 255;
                }
                count += 1;
            }
        }
        sum.map(|sum| ((sum + count / 2) / count.max(1)) as u8)
    }
}

/// A picture of the newest kind may have a color profile behind its pixels.
fn profile_end(bytes: &[u8], header: usize) -> Option<usize> {
    if header < HEADER_V5 {
        return Some(0);
    }
    let (start, size) = (number(bytes, 112)? as usize, number(bytes, 116)? as usize);
    let end = start.checked_add(size).filter(|_| size > 0);
    Some(end.filter(|end| *end <= bytes.len()).unwrap_or(0))
}

/// How large the thumbnail of a picture will be, for one that nobody has read yet.
pub fn thumbnail_size(size: (u32, u32), room: (u32, u32)) -> (u32, u32) {
    fit(size, room).0
}

/// The size of a thumbnail, and how much of the picture it shows from its upper left corner
/// on.
fn fit(size: (u32, u32), room: (u32, u32)) -> ((u32, u32), (f32, f32)) {
    let [w, h, room_w, room_h] = [size.0, size.1, room.0, room.1].map(|length| length as f32);
    let thinnest = THINNEST * room_h;
    let whole = (room_w / w).min(room_h / h).min(1.0);
    // Unless it is that thin already.
    let scale = whole
        .max((thinnest / w).min(1.0))
        .max((thinnest / h).min(1.0));
    let shown = (w.min(room_w / scale), h.min(room_h / scale));
    let pixels = |length: f32| ((length * scale).round() as u32).max(1);
    ((pixels(shown.0), pixels(shown.1)), shown)
}

/// Which pixels of the picture are below pixel number `index` of `count`. `shown` is the
/// length of the picture that all of them share.
fn samples(index: u32, count: u32, shown: f32) -> impl Iterator<Item = u32> + Clone {
    let step = shown / count as f32;
    let start = index as f32 * step;
    let used = (step.ceil() as u32).clamp(1, SAMPLES);
    let last = (shown.ceil() as u32).max(1) - 1;
    (0..used).map(move |sample| {
        let at = start + (sample as f32 + 0.5) * step / used as f32;
        (at as u32).min(last)
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const RED: u32 = 0xFFFF_0000;
    const GREEN: u32 = 0xFF00_FF00;
    const BLUE: u32 = 0xFF00_00FF;
    const WHITE: u32 = 0xFFFF_FFFF;

    fn header(length: usize, size: (i32, i32), bits: u32, compression: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        let fields = [length as u32, size.0 as u32, size.1 as u32, 1 | bits << 16];
        for value in fields.into_iter().chain([compression]) {
            bytes.extend(value.to_le_bytes());
        }
        bytes.resize(length, 0);
        bytes
    }

    fn put(bytes: &mut [u8], at: usize, value: u32) {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    /// A picture whose pixels are written as 0xAARRGGBB, from the upper left corner on.
    pub(crate) fn picture(width: u32, height: u32, pixel: impl Fn(u32, u32) -> u32) -> Vec<u8> {
        let mut bytes = header(HEADER, (width as i32, height as i32), 32, RGB);
        for y in (0..height).rev() {
            for x in 0..width {
                bytes.extend(pixel(x, y).to_le_bytes());
            }
        }
        bytes
    }

    /// The same with a channel for alpha.
    pub(crate) fn picture_v5(width: u32, height: u32, pixel: impl Fn(u32, u32) -> u32) -> Vec<u8> {
        let size = (width as i32, height as i32);
        let mut bytes = header(HEADER_V5, size, 32, BIT_FIELDS);
        let masks = [0x00FF_0000, 0xFF00, 0xFF, 0xFF00_0000];
        for (index, mask) in masks.into_iter().enumerate() {
            put(&mut bytes, HEADER + 4 * index, mask);
        }
        bytes.extend(&picture(width, height, pixel)[HEADER..]);
        bytes
    }

    fn colors(bytes: &[u8]) -> Vec<Pixel> {
        let dib = Dib::parse(bytes).unwrap();
        let all = (0..dib.height).flat_map(|y| (0..dib.width).map(move |x| (x, y)));
        all.map(|(x, y)| dib.at(x, y).0).collect()
    }

    const B: Pixel = [255, 0, 0, 255];
    const G: Pixel = [0, 255, 0, 255];
    const R: Pixel = [0, 0, 255, 255];
    const K: Pixel = [0, 0, 0, 255];

    /// What is written to a file and read again looks the same, to the last bit.
    #[test]
    fn a_picture_is_the_same_after_it_was_taken_apart() {
        // Three pixels wide, so that the rows end in the middle of four bytes.
        let color = |x: u32, y: u32| 0x0102_0304 * (x + 3 * y + 1);
        let opaque = picture(3, 5, |x, y| 0xFF00_0000 | color(x, y));
        let clear = picture_v5(3, 5, color);
        for (bytes, has_alpha) in [(opaque, false), (clear, true)] {
            let dib = Dib::parse(&bytes).unwrap();
            assert_eq!(dib.is_transparent(), has_alpha);
            let mut rows = Vec::new();
            (0..dib.height).for_each(|y| dib.add_row(y, has_alpha, &mut rows));
            assert_eq!(rows.len(), 15 * if has_alpha { 4 } else { 3 });
            let again = from_rows((3, 5), has_alpha, &rows).unwrap();
            let copy = Dib::parse(&again).unwrap();
            assert_eq!((copy.width, copy.height), (3, 5));
            assert_eq!(copy.length(), again.len(), "nothing is left over");
            assert_eq!(copy.is_transparent(), has_alpha);
            for y in 0..5 {
                for x in 0..3 {
                    let (one, other) = (dib.at(x, y), copy.at(x, y));
                    assert!(one.0 == other.0 && (!has_alpha || one.1 == other.1));
                }
            }
            assert_eq!(copy.print(), dib.print());
            assert_eq!(copy.thumbnail((180, 54)), dib.thumbnail((180, 54)));
        }
        assert_eq!(
            from_rows((3, 5), false, &[0; 44]),
            None,
            "one byte is missing"
        );
        assert_eq!(from_rows((0, 0), false, &[]), None);
        assert_eq!(from_rows((40_000, 1), false, &[0; 120_000]), None);
    }

    #[test]
    fn pictures_that_look_alike_have_the_same_print() {
        let print = |bytes: &[u8]| Dib::parse(bytes).unwrap().print();
        let one = picture(20, 10, |x, y| 0xFF00_0000 | x << 8 | y);
        // Many apps forget to fill the fourth byte.
        let other = picture(20, 10, |x, y| x << 8 | y);
        let small = Dib::parse(&one).unwrap().without_alpha().unwrap();
        assert_eq!(print(&one), print(&other));
        assert_eq!(print(&one), print(&small));
        let changed = picture(20, 10, |x, y| 0xFF00_0000 | x << 8 | y.min(8));
        assert_ne!(print(&one), print(&changed));
        let (flat, tall) = (picture(20, 10, |_, _| RED), picture(10, 20, |_, _| RED));
        assert_ne!(print(&flat), print(&tall));
    }

    #[test]
    fn the_same_picture_can_be_written_in_many_ways() {
        // Red and green above blue and black.
        let expected = [R, G, B, K];
        let pixel = |x: u32, y: u32| [[RED, GREEN], [BLUE, 0]][y as usize][x as usize];
        assert_eq!(colors(&picture(2, 2, pixel)), expected);
        assert_eq!(colors(&picture_v5(2, 2, pixel)), expected);

        let mut top_down = header(HEADER, (2, -2), 32, RGB);
        for value in [RED, GREEN, BLUE, 0] {
            top_down.extend(value.to_le_bytes());
        }
        assert_eq!(colors(&top_down), expected);

        // Three bytes for a pixel, and two to fill up the row.
        let mut small = header(HEADER, (2, 2), 24, RGB);
        small.extend([255, 0, 0, 0, 0, 0, 9, 9, 0, 0, 255, 0, 255, 0, 9, 9]);
        assert_eq!(colors(&small), expected);

        // Five, six and five bits, with the masks behind the header.
        let mut masks = header(HEADER, (2, 2), 16, BIT_FIELDS);
        for value in [0xF800_u32, 0x07E0, 0x001F] {
            masks.extend(value.to_le_bytes());
        }
        for value in [0x001F_u16, 0, 0xF800, 0x07E0] {
            masks.extend(value.to_le_bytes());
        }
        assert_eq!(colors(&masks), expected);
        let mut fives = header(HEADER, (2, 2), 16, RGB);
        for value in [0x001F_u16, 0, 0x7C00, 0x03E0] {
            fives.extend(value.to_le_bytes());
        }
        assert_eq!(colors(&fives), expected);

        // Numbers of colors, with 1, 4 and 8 bits.
        let table = [0_u32, 0x00FF_0000, 0x0000_FF00, 0x0000_00FF];
        for (bits, rows) in [(4, [0x30, 0x12]), (8, [3, 1])] {
            let mut few = header(HEADER, (2, 2), bits, RGB);
            put(&mut few, 32, 4);
            table
                .iter()
                .for_each(|color| few.extend(color.to_le_bytes()));
            for (index, row) in rows.into_iter().enumerate() {
                let second = if bits == 8 { [0, 2][index] } else { 0 };
                few.extend([row, second, 0, 0]);
            }
            assert_eq!(colors(&few), expected, "{bits} bits");
        }
        let mut two = header(HEADER, (3, 1), 1, RGB);
        table[..2]
            .iter()
            .for_each(|color| two.extend(color.to_le_bytes()));
        two.extend([0b1010_0000, 0, 0, 0]);
        assert_eq!(colors(&two), [R, K, R]);
    }

    #[test]
    fn a_broken_picture_is_none() {
        let good = picture(3, 2, |_, _| WHITE);
        assert!(Dib::parse(&good).is_some());
        assert!(
            Dib::parse(&good[..good.len() - 1]).is_none(),
            "a part is missing"
        );
        assert!(Dib::parse(&[]).is_none() && Dib::parse(&good[..39]).is_none());
        for (at, value) in [
            (0, 12),          // the header of another century
            (0, 200),         // no header at all
            (0, u32::MAX),    //
            (4, 0),           // nothing in it
            (4, u32::MAX),    // a negative width
            (8, 0),           //
            (8, 0x8000_0000), // nobody can turn that around
            (12, 1 | 7 << 16),
            (16, 1), // compressed
            (16, 4),
            (32, u32::MAX), // more colors than memory
            (4, 40_000),
        ] {
            let mut bad = good.clone();
            put(&mut bad, at, value);
            assert!(Dib::parse(&bad).is_none(), "{value} at {at}");
        }
        // The size of the rows does not fit into any number.
        let huge = header(HEADER, (32_767, 32_767), 32, RGB);
        assert!(Dib::parse(&huge).is_none());
        // More memory than it needs is no mistake, and is not a part of it.
        let mut roomy = good.clone();
        roomy.extend([7; 100]);
        assert_eq!(Dib::parse(&roomy).unwrap().length(), good.len());
    }

    #[test]
    fn a_color_profile_belongs_to_the_picture() {
        let mut bytes = picture_v5(2, 1, |_, _| RED);
        let end = bytes.len();
        put(&mut bytes, 112, end as u32);
        put(&mut bytes, 116, 30);
        assert_eq!(Dib::parse(&bytes).unwrap().length(), end, "it is not there");
        bytes.extend([1; 40]);
        assert_eq!(Dib::parse(&bytes).unwrap().length(), end + 30);
    }

    #[test]
    fn a_thumbnail_is_the_whole_picture_but_smaller() {
        let size = |w: u32, h: u32| fit((w, h), (180, 54)).0;
        assert_eq!(size(1920, 1200), (86, 54));
        assert_eq!(size(1920, 300), (180, 28));
        assert_eq!(size(540, 540), (54, 54));
        assert_eq!(size(16, 16), (16, 16), "it never grows");
        assert_eq!(size(1, 1), (1, 1));
        let half = |x: u32, _: u32| if x < 400 { RED } else { BLUE };
        let bytes = picture(800, 500, half);
        let small = Dib::parse(&bytes).unwrap().thumbnail((180, 54));
        assert_eq!((small.width, small.height), (86, 54));
        assert_eq!(small.bgra.len(), 86 * 54 * 4);
        let at = |x: usize, y: usize| &small.bgra[(y * 86 + x) * 4..][..4];
        for y in [0, 30, 53] {
            assert_eq!((at(0, y), at(42, y)), (&R[..], &R[..]));
            assert_eq!((at(43, y), at(85, y)), (&B[..], &B[..]));
        }
    }

    #[test]
    fn a_long_thin_picture_loses_its_end_and_not_its_face() {
        // A page from a browser: 24 pixels wide would be 5 pixels otherwise.
        let ((w, h), shown) = fit((1000, 12_000), (180, 54));
        assert_eq!((w, h), (24, 54));
        assert!((shown.0 - 1000.0).abs() < 0.1 && (2200.0..2300.0).contains(&shown.1));
        let ((w, h), shown) = fit((6000, 60), (180, 54));
        assert_eq!((w, h), (180, 24));
        assert!((shown.0 - 454.5).abs() < 1.0 && shown.1 == 60.0);
        // One that is already that thin stays as it is.
        assert_eq!(fit((400, 3), (180, 54)).0, (180, 3));
        assert_eq!(fit((2, 700), (180, 54)).0, (2, 54));
        let top = |_: u32, y: u32| if y < 2000 { GREEN } else { RED };
        let bytes = picture(100, 12_000, top);
        let small = Dib::parse(&bytes).unwrap().thumbnail((180, 54));
        assert!(
            small.bgra.chunks(4).all(|pixel| pixel == G),
            "its beginning"
        );
    }

    #[test]
    fn transparent_pixels_stay_transparent_unless_all_are() {
        let color = |bytes: &[u8]| {
            let small = Dib::parse(bytes).unwrap().thumbnail((180, 54));
            let pixel: Pixel = small.bgra[..4].try_into().unwrap();
            pixel
        };
        let half = |x: u32, _: u32| if x == 0 { 0x80FF_0000 } else { RED };
        assert_eq!(color(&picture_v5(2, 1, half)), [0, 0, 128, 128]);
        // The app has only forgotten to fill that channel.
        assert_eq!(color(&picture_v5(2, 1, |_, _| 0x00FF_0000)), R);
        // In an old header, there is no such channel, whatever is written there.
        assert_eq!(color(&picture(2, 1, half)), R);
    }

    #[test]
    fn a_picture_without_transparency_needs_a_quarter_less() {
        let pixel = |x: u32, y: u32| [RED, GREEN, BLUE, 0][(x + 2 * y) as usize % 4];
        for bytes in [
            picture(5, 3, pixel),
            picture_v5(5, 3, |x, y| WHITE ^ pixel(x, y) | 0xFF << 24),
        ] {
            let dib = Dib::parse(&bytes).unwrap();
            let packed = dib.without_alpha().unwrap();
            assert_eq!(packed.len(), HEADER + 16 * 3);
            assert_eq!(packed.capacity(), packed.len(), "it never had to grow");
            assert_eq!(colors(&packed), colors(&bytes), "nothing is lost");
        }
        let glass = picture_v5(5, 3, |x, _| 0x3000_0000 * x);
        assert!(Dib::parse(&glass).unwrap().without_alpha().is_none());
        let small = Dib::parse(&picture(5, 3, pixel))
            .unwrap()
            .without_alpha()
            .unwrap();
        assert!(
            Dib::parse(&small).unwrap().without_alpha().is_none(),
            "it is that small"
        );
    }

    /// The largest picture that is kept takes only a moment.
    #[test]
    fn a_screen_is_shrunk_in_no_time() {
        let bytes = picture(1920, 1200, |x, y| WHITE ^ (x * y));
        let start = std::time::Instant::now();
        let dib = Dib::parse(&bytes).unwrap();
        let small = dib.thumbnail((180, 54));
        assert_eq!((small.width, small.height), (86, 54));
        assert!(start.elapsed() < std::time::Duration::from_millis(1500));
    }
}
