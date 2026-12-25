//! Emoji in color, each of them drawn once and then kept as a small picture.
//!
//! The emoji of Windows 11 have many layers with gradients. Direct2D needs several
//! milliseconds for one of them the first time, and still one every other time. A page
//! full of them would stop the popover for half a second, and slow down every step of the
//! wheel. So a thread draws them in memory, in the order in which they are wanted, and the
//! popover shows each one as soon as it is there.
//!
//! Nothing stays on the GPU when the popover closes. The few that came first stay in
//! memory, because they are the first ones that are seen the next time.

use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use windows::core::{w, Result, HSTRING};
use windows::Win32::Foundation::{E_OUTOFMEMORY, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, ID2D1SolidColorBrush,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_ISOLATED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

use crate::core::geometry::RectF;
use crate::platform::screen::Picture;
use crate::platform::worker::{Requests, Wake, Worker};
use crate::ui::compositor::{Canvas, Renderer, Sheet, TextAlign, TextStyle};
use crate::ui::theme;

pub type Emoji = &'static str;

/// Blue, green, red and alpha, multiplied with alpha.
type Pixels = Vec<[u8; 4]>;

/// The side of a picture in relation to the size of its font. All emoji fit into it.
const SIDE: f32 = 1.25;
/// How far these are below the middle of their line, in the same way.
const SINK: f32 = 0.077;
/// How many stay in memory: two pages, with half a megabyte.
const KEPT: usize = 128;
/// Direct2D remembers so much about each emoji that a page of them takes 20 MB. It has to
/// forget that as soon as nobody has wanted another one for a while. To begin again takes
/// 10 ms.
const LINGER: Duration = Duration::from_millis(400);

/// In whole pixels, for a font of this many pixels.
fn side(font: f32) -> u32 {
    (font * SIDE).ceil().max(1.0) as u32
}

/// Draws single emoji in memory, without the GPU.
struct Press {
    font: f32,
    picture: Picture,
    target: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    format: IDWriteTextFormat,
}

impl Press {
    fn new(font: f32) -> Result<Self> {
        let side = side(font) as i32;
        let picture = Picture::new(side, side).ok_or(E_OUTOFMEMORY)?;
        let look = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        // SAFETY: standard creation with complete descriptions. This thread alone uses the
        // objects. The fonts are not shared, so all that is known about them goes with it.
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let target = factory.CreateDCRenderTarget(&look)?;
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            // Every emoji has colors of its own.
            let brush = target.CreateSolidColorBrush(&D2D1_COLOR_F::default(), None)?;
            let fonts: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_ISOLATED)?;
            let format = fonts.CreateTextFormat(
                &HSTRING::from(theme::FONT_EMOJI),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                font,
                w!(""),
            )?;
            format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            Ok(Self {
                font,
                picture,
                target,
                brush,
                format,
            })
        }
    }

    fn draw(&mut self, emoji: Emoji) -> Result<Pixels> {
        let side = self.picture.width();
        let area = RECT {
            left: 0,
            top: 0,
            right: side,
            bottom: side,
        };
        let text: Vec<u16> = emoji.encode_utf16().collect();
        // It is wider than the picture, or the line would be broken.
        let (side, sink) = (side as f32, SINK * self.font);
        let line = D2D_RECT_F {
            left: -side,
            top: -sink,
            right: 2.0 * side,
            bottom: side - sink,
        };
        // SAFETY: the picture outlives the drawing, which ends before anybody reads it.
        unsafe {
            self.target.BindDC(self.picture.dc(), &area)?;
            self.target.BeginDraw();
            self.target.Clear(Some(&D2D1_COLOR_F::default()));
            self.target.DrawText(
                &text,
                &self.format,
                &line,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            self.target.EndDraw(None, None)?;
        }
        Ok(self.picture.finished().to_vec())
    }
}

/// What the thread should draw, from the most important one on.
struct Order {
    /// The size of the font in pixels.
    font: f32,
    emoji: Vec<Emoji>,
}

/// `None` in the end, if it cannot draw any.
type Drawn = Option<(Emoji, Pixels)>;

fn serve(requests: &Requests<Order>, drawn: &Sender<Drawn>) -> Result<()> {
    let mut press: Option<Press> = None;
    let mut rest = Vec::new();
    loop {
        // With something left to do, it only looks whether there is a new order.
        let patience = if rest.is_empty() {
            LINGER
        } else {
            Duration::ZERO
        };
        let deadline = press.is_some().then(|| Instant::now() + patience);
        match requests.batch_until(deadline) {
            Wake::End => return Ok(()),
            Wake::Overdue if rest.is_empty() => press = None,
            Wake::Overdue => {}
            Wake::Request(mut orders) => {
                // Whatever was wanted before is out of sight now.
                let Some(order) = orders.pop() else {
                    continue;
                };
                if press.as_ref().is_none_or(|press| press.font != order.font) {
                    press = Some(Press::new(order.font)?);
                }
                rest = order.emoji;
                rest.reverse();
            }
        }
        if let (Some(press), Some(emoji)) = (&mut press, rest.pop()) {
            // Nobody listens any more if the popover has closed meanwhile.
            let _ = drawn.send(Some((emoji, press.draw(emoji)?)));
        }
    }
}

/// The thread, and what comes from it.
struct Workshop {
    worker: Worker<Order>,
    drawn: Receiver<Drawn>,
}

impl Workshop {
    fn open() -> Self {
        let (sender, drawn) = channel();
        let worker = Worker::start("emoji", move |requests| {
            if let Err(error) = serve(&requests, &sender) {
                tracing::warn!(%error, "cannot draw emoji beforehand");
                let _ = sender.send(None);
            }
        });
        Self { worker, drawn }
    }
}

/// The pictures of all emoji that were wanted so far.
#[derive(Default)]
pub struct Stamps {
    /// The size of the font in pixels. Everything else belongs to it.
    font: f32,
    /// Where each picture is, counted through all sheets.
    places: HashMap<Emoji, usize>,
    sheets: Vec<Sheet>,
    /// The first ones that were drawn. They stay when the popover closes.
    kept: Vec<(Emoji, Pixels)>,
    workshop: Option<Workshop>,
    /// What the thread still has to draw.
    ordered: Vec<Emoji>,
    /// Something is not there yet, although it is in sight.
    is_waiting: bool,
    /// The thread cannot draw any, so they are drawn on the spot, however long that takes.
    is_broken: bool,
}

impl Stamps {
    /// Takes the pictures that were drawn meanwhile, and orders the others: first the
    /// ones `in_sight`, and then those that may be seen soon.
    pub fn prepare(&mut self, renderer: &Renderer, font: f32, in_sight: &[Emoji], soon: &[Emoji]) {
        if self.font != font {
            *self = Self {
                font,
                is_broken: self.is_broken,
                ..Self::default()
            };
        }
        self.is_waiting = false;
        if self.is_broken || in_sight.is_empty() {
            return;
        }
        if self.sheets.is_empty() {
            self.unpack(renderer);
        }
        while let Some(drawn) = self.next_drawn() {
            let Some((emoji, pixels)) = drawn else {
                self.close();
                self.is_broken = true;
                return;
            };
            if !self.places.contains_key(emoji) {
                self.put(renderer, emoji, &pixels);
                if self.kept.len() < KEPT {
                    self.kept.push((emoji, pixels));
                }
            }
        }
        let mut missing = Vec::new();
        for (index, emoji) in in_sight.iter().chain(soon).copied().enumerate() {
            if !self.places.contains_key(emoji) && !missing.contains(&emoji) {
                missing.push(emoji);
                self.is_waiting |= index < in_sight.len();
            }
        }
        if !missing.is_empty() && missing != self.ordered {
            let workshop = self.workshop.get_or_insert_with(Workshop::open);
            workshop.worker.send(Order {
                font,
                emoji: missing.clone(),
            });
        }
        self.ordered = missing;
    }

    fn next_drawn(&mut self) -> Option<Drawn> {
        let drawn = self.workshop.as_ref()?.drawn.try_recv().ok()?;
        if let Some((emoji, _)) = &drawn {
            self.ordered.retain(|ordered| ordered != emoji);
        }
        Some(drawn)
    }

    /// Brings the ones that are still in memory to the GPU.
    fn unpack(&mut self, renderer: &Renderer) {
        let side = side(self.font);
        for some in self.kept.chunks(Sheet::room(side)) {
            let pictures: Vec<_> = some.iter().map(|(_, pixels)| pixels.as_slice()).collect();
            match renderer.sheet(side, &pictures) {
                Ok(sheet) => self.sheets.push(sheet),
                // They are drawn again then.
                Err(error) => return tracing::warn!(%error, "cannot show the emoji at once"),
            }
            for (emoji, _) in some {
                self.places.insert(*emoji, self.places.len());
            }
        }
    }

    /// Puts a new one at the next free place.
    fn put(&mut self, renderer: &Renderer, emoji: Emoji, pixels: &[[u8; 4]]) {
        let (side, place) = (side(self.font), self.places.len());
        let (sheet, index) = (place / Sheet::room(side), place % Sheet::room(side));
        let is_there = if sheet == self.sheets.len() {
            let sheet = renderer.sheet(side, &[pixels]);
            sheet.map(|sheet| self.sheets.push(sheet))
        } else {
            renderer.put(&self.sheets[sheet], index, pixels)
        };
        match is_there {
            Ok(()) => {
                self.places.insert(emoji, place);
            }
            Err(error) => {
                tracing::warn!(%error, "no room for more emoji");
                self.is_broken = true;
            }
        }
    }

    pub fn is_waiting(&self) -> bool {
        self.is_waiting
    }

    /// Shows one in the middle of `cell`, or nothing if it is not there yet.
    pub fn draw(&self, canvas: &mut Canvas, emoji: Emoji, cell: &RectF) {
        if let Some(place) = self.places.get(emoji) {
            let room = Sheet::room(side(self.font));
            canvas.stamp(&self.sheets[place / room], place % room, cell);
        } else if self.is_broken {
            let ink = canvas.ink().primary;
            canvas.plain_text(emoji, cell, TextStyle::Emoji, TextAlign::Center, ink);
        }
    }

    /// Gives back everything but the few that stay in memory.
    pub fn close(&mut self) {
        *self = Self {
            font: self.font,
            kept: std::mem::take(&mut self.kept),
            ..Self::default()
        };
    }

    #[cfg(test)]
    pub fn has_gpu_resources(&self) -> bool {
        !self.sheets.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    use crate::core::events::Surface;
    use crate::core::input_catalog::Catalog;
    use crate::platform::window::OverlayWindow;
    use crate::platform::{live_test_lock, OleGuard};
    use crate::ui::theme::Ink;

    const FONT: f32 = 26.0;

    fn all() -> Vec<Emoji> {
        let sections = Catalog::Emoji.sections();
        sections.into_iter().flat_map(|(_, items)| items).collect()
    }

    /// Asks again and again, as the popover does with every frame.
    fn wait_for(stamps: &mut Stamps, renderer: &Renderer, font: f32, emoji: &[Emoji]) -> usize {
        let began = Instant::now();
        let mut frames = 0;
        loop {
            stamps.prepare(renderer, font, emoji, &[]);
            if !stamps.is_waiting() {
                return frames;
            }
            assert!(
                began.elapsed() < Duration::from_secs(20),
                "it takes forever"
            );
            std::thread::sleep(Duration::from_millis(5));
            frames += 1;
        }
    }

    /// The widest and the highest ones are among these.
    #[test]
    fn an_emoji_fills_its_picture_but_is_not_cut_off() {
        for font in [20.0, FONT, 39.0] {
            let mut press = Press::new(font).unwrap();
            let side = side(font) as usize;
            for emoji in all().into_iter().step_by(71).chain(["😇", "🚀", "🧑‍💻"]) {
                let pixels = press.draw(emoji).unwrap();
                assert_eq!(pixels.len(), side * side);
                let is_drawn = |index: usize| pixels[index][3] > 8;
                let drawn: Vec<_> = (0..pixels.len()).filter(|index| is_drawn(*index)).collect();
                let rows = drawn.iter().map(|index| index / side);
                let columns = drawn.iter().map(|index| index % side);
                for (least, most) in [
                    (rows.clone().min(), rows.max()),
                    (columns.clone().min(), columns.max()),
                ] {
                    let (before, after) = (least.unwrap(), side - 1 - most.unwrap());
                    assert!(before > 0 && after > 0, "{emoji} at {font}: cut off");
                }
                assert!(drawn.len() * 5 > pixels.len(), "{emoji} is not small");
                let is_colored = |pixel: &[u8; 4]| pixel[0].abs_diff(pixel[2]) > 24;
                assert!(pixels.iter().any(is_colored), "{emoji} has colors");
            }
        }
    }

    #[test]
    fn everything_that_is_wanted_comes_in_this_order() {
        let (sender, drawn) = channel();
        let worker = Worker::start("test", move |requests| {
            let _ = serve(&requests, &sender);
        });
        let send = |emoji: &[Emoji]| {
            worker.send(Order {
                font: FONT,
                emoji: emoji.to_vec(),
            });
        };
        let next = || {
            let drawn = drawn.recv_timeout(Duration::from_secs(20)).unwrap();
            drawn.unwrap().0
        };
        send(&["😀", "🔥", "👍"]);
        assert_eq!([next(), next(), next()], ["😀", "🔥", "👍"]);
        // The user has scrolled on before all of these were drawn.
        send(&all());
        next();
        send(&["🚀"]);
        let more = (0..99).take_while(|_| next() != "🚀").count();
        assert!(more < 20, "{more} came first");
    }

    #[test]
    fn what_came_first_is_there_at_once_the_next_time() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let renderer = Renderer::new().unwrap();
        let (mut stamps, some) = (Stamps::default(), &all()[..24]);
        assert!(wait_for(&mut stamps, &renderer, FONT, some) > 0);
        assert!(stamps.has_gpu_resources() && stamps.workshop.is_some());
        // Nobody waits for what is out of sight.
        stamps.prepare(&renderer, FONT, some, &["🚀"]);
        assert!(!stamps.is_waiting() && stamps.ordered == ["🚀"]);

        stamps.close();
        assert!(!stamps.has_gpu_resources() && stamps.workshop.is_none());
        assert!((24..=25).contains(&stamps.kept.len()));
        assert_eq!(wait_for(&mut stamps, &renderer, FONT, some), 0);
        assert!(stamps.workshop.is_none(), "nothing had to be drawn");
        assert!(stamps.has_gpu_resources());

        // Another monitor needs other pictures.
        assert!(wait_for(&mut stamps, &renderer, FONT * 1.5, &some[..8]) > 0);
        assert_eq!((stamps.places.len(), stamps.kept.len()), (8, 8));
    }

    /// As if somebody scrolled through all emoji, again and again.
    #[test]
    fn hundreds_of_them_do_not_fill_the_memory_of_the_driver() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let window = OverlayWindow::new(Surface::Clipboard, Rc::default()).unwrap();
        let mut surface = renderer.create_surface(window.hwnd()).unwrap();
        renderer.resize_surface(&mut surface, 100, 100, 96).unwrap();
        let (all, cell) = (all(), RectF::new(0.0, 0.0, 100.0, 100.0));
        let pixels = vec![[9; 4]; (side(FONT) as usize).pow(2)];
        let mut scroll_through = || {
            // They are there at once, so this is about nothing but their way to the GPU.
            let (sender, drawn) = channel();
            let worker = Worker::start("test", |orders: Requests<Order>| {
                while !matches!(orders.batch_until(None), Wake::End) {}
            });
            let mut stamps = Stamps {
                font: FONT,
                workshop: Some(Workshop { worker, drawn }),
                ..Stamps::default()
            };
            for some in all.chunks(3) {
                for emoji in some {
                    sender.send(Some((*emoji, pixels.clone()))).unwrap();
                }
                stamps.prepare(&renderer, FONT, some, &[]);
                assert!(!stamps.is_waiting());
                let paint = |canvas: &mut Canvas| {
                    some.iter()
                        .for_each(|emoji| stamps.draw(canvas, emoji, &cell));
                };
                // Without waiting for the screen.
                renderer.pixels(&surface, Ink::LIGHT, paint);
            }
            assert_eq!(stamps.sheets.len(), 4);
            stamps.close();
            renderer.trim();
            renderer.video_memory()
        };
        let first = scroll_through();
        let later = (0..4).map(|_| scroll_through()).max().unwrap();
        assert!(later < first + 2_000_000, "{first} bytes, then {later}");
    }

    #[test]
    fn only_a_few_stay_in_memory() {
        let mut stamps = Stamps {
            font: FONT,
            ..Stamps::default()
        };
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let renderer = Renderer::new().unwrap();
        let (sender, drawn) = channel();
        let worker = Worker::start(
            "test",
            |requests: Requests<Order>| {
                while requests.next().is_some() {}
            },
        );
        stamps.workshop = Some(Workshop { worker, drawn });
        let side = side(FONT) as usize;
        let all = all();
        for emoji in &all {
            let pixels = vec![[0; 4]; side * side];
            sender.send(Some((*emoji, pixels))).unwrap();
        }
        stamps.prepare(&renderer, FONT, &all, &[]);
        assert!(!stamps.is_waiting());
        assert_eq!((stamps.places.len(), stamps.kept.len()), (all.len(), KEPT));
        assert_eq!(stamps.sheets.len(), all.len().div_ceil(Sheet::room(33)));
        // Two pages at 150 %, in bytes.
        assert!(KEPT * (super::side(1.5 * FONT).pow(2) as usize) * 4 < 1_300_000);

        // Without the thread, they are still shown.
        sender.send(None).unwrap();
        stamps.prepare(&renderer, FONT, &all, &[]);
        assert!(stamps.is_broken && !stamps.is_waiting() && !stamps.has_gpu_resources());
    }
}
