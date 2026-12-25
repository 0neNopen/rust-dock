//! Pictures as PNG files: a lot smaller than on the clipboard, and still the same to the
//! last bit. Windows reads and writes them.

use windows::core::Result;
use windows::Win32::Foundation::{E_INVALIDARG, E_OUTOFMEMORY, E_POINTER};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat24bppBGR,
    GUID_WICPixelFormat32bppBGRA, IWICImagingFactory, WICBitmapDitherTypeNone,
    WICBitmapEncoderNoCache, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{
    CoCreateInstance, IStream, CLSCTX_INPROC_SERVER, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET,
};
use windows::Win32::UI::Shell::SHCreateMemStream;

use crate::core::clipboard_state::LARGEST_COPY;
use crate::core::dib::{from_rows, Dib};
use crate::core::password::wipe;

/// How many rows are written at once.
const BAND: u32 = 64;

fn factory() -> Result<IWICImagingFactory> {
    // SAFETY: a plain call.
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

/// Everything that was written to a stream in memory.
fn read_all(stream: &IStream) -> Result<Vec<u8>> {
    let (mut stat, mut count) = (STATSTG::default(), 0);
    // SAFETY: plain COM calls. All that is read fits into its buffer.
    unsafe {
        stream.Stat(&mut stat, STATFLAG_NONAME)?;
        let mut bytes = vec![0; stat.cbSize as usize];
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        let (target, room) = (bytes.as_mut_ptr().cast(), bytes.len() as u32);
        stream.Read(target, room, Some(&mut count)).ok()?;
        bytes.truncate(count as usize);
        Ok(bytes)
    }
}

/// Requires COM on this thread, as `decode` does.
pub fn encode(dib: &Dib) -> Result<Vec<u8>> {
    let has_alpha = dib.is_transparent();
    let (wanted, bytes) = if has_alpha {
        (GUID_WICPixelFormat32bppBGRA, 4)
    } else {
        (GUID_WICPixelFormat24bppBGR, 3)
    };
    let mut format = wanted;
    let mut rows = Vec::with_capacity((dib.width * bytes * BAND) as usize);
    // SAFETY: plain COM calls. `rows` has as many bytes as each call is told.
    unsafe {
        let stream = SHCreateMemStream(None).ok_or(E_OUTOFMEMORY)?;
        let encoder = factory()?.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        encoder.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let frame = frame.ok_or(E_POINTER)?;
        frame.Initialize(None)?;
        frame.SetSize(dib.width, dib.height)?;
        // It says here what it would write instead.
        frame.SetPixelFormat(&mut format)?;
        if format != wanted {
            return Err(E_INVALIDARG.into());
        }
        for first in (0..dib.height).step_by(BAND as usize) {
            let count = BAND.min(dib.height - first);
            rows.clear();
            (first..first + count).for_each(|y| dib.add_row(y, has_alpha, &mut rows));
            frame.WritePixels(count, dib.width * bytes, &rows)?;
        }
        frame.Commit()?;
        encoder.Commit()?;
        wipe(&mut rows);
        read_all(&stream)
    }
}

/// Makes a picture for the clipboard out of a file. It is not larger than anything that
/// can be copied.
pub fn decode(png: &[u8]) -> Result<Vec<u8>> {
    let factory = factory()?;
    // SAFETY: plain COM calls. The stream reads from `png`, which outlives it, and the
    // pixels fit their buffer.
    unsafe {
        let stream = factory.CreateStream()?;
        stream.InitializeFromMemory(png)?;
        let decoder = factory.CreateDecoderFromStream(
            &stream,
            std::ptr::null(),
            WICDecodeMetadataCacheOnDemand,
        )?;
        let frame = decoder.GetFrame(0)?;
        let (mut width, mut height) = (0, 0);
        frame.GetSize(&mut width, &mut height)?;
        let has_alpha = frame.GetPixelFormat()? == GUID_WICPixelFormat32bppBGRA;
        let (format, bytes) = if has_alpha {
            (GUID_WICPixelFormat32bppBGRA, 4)
        } else {
            (GUID_WICPixelFormat24bppBGR, 3)
        };
        let size = u64::from(width) * u64::from(height) * bytes;
        if size > LARGEST_COPY as u64 {
            return Err(E_INVALIDARG.into());
        }
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &frame,
            &format,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let mut rows = vec![0; size as usize];
        converter.CopyPixels(std::ptr::null(), width * bytes as u32, &mut rows)?;
        let dib = from_rows((width, height), has_alpha, &rows);
        wipe(&mut rows);
        dib.ok_or_else(|| E_INVALIDARG.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::dib::tests::{picture, picture_v5};
    use crate::platform::OleGuard;
    use std::time::Instant;

    fn rows(bytes: &[u8]) -> (u32, u32, bool, Vec<u8>) {
        let dib = Dib::parse(bytes).unwrap();
        let (has_alpha, mut rows) = (dib.is_transparent(), Vec::new());
        (0..dib.height).for_each(|y| dib.add_row(y, has_alpha, &mut rows));
        (dib.width, dib.height, has_alpha, rows)
    }

    #[test]
    fn a_picture_comes_out_of_its_file_as_it_went_in() {
        let _ole = OleGuard::new().unwrap();
        let color = |x: u32, y: u32| (x * 7919) ^ (y * 104_729) << 3;
        // More rows than are written at once, and rows of every length.
        for (width, height) in [(1, 1), (33, 7), (250, 200)] {
            let opaque = picture(width, height, |x, y| 0xFF00_0000 | color(x, y));
            let clear = picture_v5(width, height, |x, y| 0x4000_0000 | color(x, y));
            for (bytes, has_alpha) in [(opaque, false), (clear, true)] {
                let png = encode(&Dib::parse(&bytes).unwrap()).unwrap();
                assert!(png.starts_with(b"\x89PNG"));
                let again = decode(&png).unwrap();
                assert!(rows(&again) == rows(&bytes), "{width}x{height}");
                assert_eq!(rows(&again).2, has_alpha);
            }
        }
    }

    #[test]
    fn a_broken_file_is_an_error() {
        let _ole = OleGuard::new().unwrap();
        let bytes = picture(60, 60, |x, y| x * y);
        let png = encode(&Dib::parse(&bytes).unwrap()).unwrap();
        for broken in [&b""[..], b"no picture", &png[..20]] {
            assert!(decode(broken).is_err());
        }
        // Windows may show the rest of it as black.
        if let Ok(rest) = decode(&png[..png.len() / 3]) {
            assert!(Dib::parse(&rest).is_some());
        }
    }

    /// All of the screen of this PC, which has a lot of the same color as most screens.
    #[test]
    fn a_whole_screen_gets_a_lot_smaller() {
        let _ole = OleGuard::new().unwrap();
        let screen = picture(1920, 1200, |x, y| 0xFF20_2020 | (x / 40 + y / 40) << 8);
        let start = Instant::now();
        let png = encode(&Dib::parse(&screen).unwrap()).unwrap();
        let encoded = start.elapsed();
        assert!(png.len() * 20 < screen.len(), "{} bytes", png.len());
        assert!(rows(&decode(&png).unwrap()) == rows(&screen));
        println!("{encoded:?} to write, {:?} for both", start.elapsed());
    }
}
