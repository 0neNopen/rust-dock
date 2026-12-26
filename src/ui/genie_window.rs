//! Shows how a window flows into its icon on the dock, or out of it.
//!
//! There is a window for that only as long as it takes. It lets every click through, and is
//! below the dock, so that the stream runs behind the glass and the icon.
//!
//! Windows tells of a minimized window only when it is no longer on the screen, so its
//! picture has to be there before that. Everything gets ready while the button of the mouse
//! is still down, see `prepare`. If that is the button of the window itself, the picture is
//! above it at once, see `cover`. When there was no time for all of this, the stream is
//! already on its way when it begins.

use std::rc::Rc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use windows::core::Result;
use windows::Win32::Foundation::{E_OUTOFMEMORY, HWND};

use crate::core::events::WindowId;
use crate::core::genie::{Cue, Direction, Flow, Funnel, Row};
use crate::core::geometry::{RectF, RectPx};
use crate::platform::snapshot::{self, Shot};
use crate::platform::win_tracker::is_minimized;
use crate::platform::window::{EventQueue, OverlayWindow};
use crate::ui::compositor::{Canvas, GlassSurface, Photo, Renderer, Rim, Strip, TextAlign};
use crate::ui::painter::{faded, Painter, WHITE};
use crate::ui::theme;

/// The corners of a window, in DIPs.
const CORNER: f32 = 8.0;
/// Without a picture after this time, a card of glass flows instead.
const PATIENCE: Duration = Duration::from_millis(160);
/// A picture that was drawn is on the screen after this time.
const APPEARS: Duration = Duration::from_millis(25);
/// Windows has minimized a window, but a last frame may still show it.
const LINGERS: Duration = Duration::from_millis(16);
/// At least so many empty frames follow after the last one with something to see. Without
/// them, Windows does not blur the glass of the dock again once the window has gone, and
/// what was below it last would stay there.
const CLEARS: u8 = 3;
/// An app that does nothing for so long is left alone.
const RESPONDS: Duration = Duration::from_millis(500);
/// How long it takes from the moment when a window is back to its first picture.
const FIRST_PICTURE: Duration = Duration::from_millis(60);

/// How much of the picture is glass where the stream is deepest.
const MELTS: f32 = 0.45;
/// The light on the stream, at its sides and in its middle.
const SHEEN: [f32; 2] = [0.50, 0.07];
/// The rim, as on the glass of the dock: a dark line, and a bright one inside of it.
const RIM: f32 = 0.55;
const RIM_DARK: f32 = 0.16;

/// Which window it is about, and where everything is on the screen, in pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Journey {
    pub window: WindowId,
    pub direction: Direction,
    /// The place of the window while it is not minimized.
    pub place: RectPx,
    pub icon: RectPx,
    /// Where the icon may be until the end, because the dock slides or its icons grow.
    pub room: RectPx,
    pub monitor: RectPx,
    pub dpi_scale: f32,
    /// For the card of glass.
    pub app: (String, String),
    pub title: String,
}

#[derive(Debug, Clone, Copy)]
enum Stage {
    /// The picture is not there yet, or the window has not gone yet.
    Waiting,
    Flowing,
    /// The picture is where the window will be, since then.
    Holding(Instant),
    /// Nothing is to be seen any more, and so many frames are left.
    Clearing(u8),
    Over,
}

pub struct GenieWindow {
    journey: Journey,
    funnel: Funnel,
    flow: Flow,
    stage: Stage,
    since: Instant,
    /// When the window had to go, or to come back. Until then, everything only gets ready.
    started: Option<Instant>,
    /// Since when the window is in the state that it should have.
    settled: Option<Instant>,
    /// The window looks like its picture, so that may be seen above it before the start.
    covers: bool,
    /// Since when anybody can see the picture.
    shown: Option<Instant>,
    /// The window has gone before that.
    is_late: bool,
    shot: Option<Receiver<Shot>>,
    stream: Option<Stream>,
    /// It is a picture of the window, and no card of glass.
    is_real: bool,
    is_new: bool,
    is_drawn: bool,
    opacity: f32,
    /// Where the window is on the screen.
    bounds: RectPx,
    surface: GlassSurface,
    /// Goes last, after everything that is drawn into it.
    _window: OverlayWindow,
}

fn on_canvas(place: &RectPx, bounds: &RectPx) -> RectF {
    let place = place.offset(-bounds.left, -bounds.top);
    RectF::new(
        place.left as f32,
        place.top as f32,
        place.width() as f32,
        place.height() as f32,
    )
}

/// White light on glass that bends away at both sides, multiplied with alpha. `width` is
/// how many pixels of it are seen, between an empty one at each side.
fn sheen(width: f32) -> Vec<u8> {
    let light = |x: f32| {
        let side = x.min(1.0 - x).max(0.0);
        let [edge, middle] = SHEEN;
        // Light comes from the upper left, so there is a second, softer reflection.
        let glint = 0.10 * (-((x - 0.24) / 0.07).powi(2)).exp();
        middle + (edge - middle) * (-side / 0.05).exp() + glint
    };
    let last = width.ceil() as usize + 1;
    let pixel = |index: usize| {
        let light = match index {
            0 => 0.0,
            index if index == last => 0.0,
            _ => light((index as f32 - 0.5) / width),
        };
        [(light.min(1.0) * 255.0).round() as u8; 4]
    };
    (0..=last).flat_map(pixel).collect()
}

/// The picture of a window, and narrower ones of it for where the stream is narrow. A pixel
/// of the screen would only see one of many pixels otherwise, and text would flicker.
struct Stream {
    /// The width of the window.
    width: f32,
    height: u32,
    /// Each is half as wide as the one before it, with the light on it. An empty pixel at
    /// both sides is not counted.
    copies: Vec<(Photo, Photo)>,
}

impl Stream {
    /// No copy is narrower than this. An icon has 44 pixels or more.
    const NARROWEST: f32 = 40.0;

    fn new(renderer: &mut Renderer, picture: Photo) -> Result<Self> {
        let (width, height) = picture.size;
        let mut stream = Self {
            width: (width - 2) as f32,
            height,
            copies: Vec::new(),
        };
        let mut next = Some(picture);
        while let Some(picture) = next.take() {
            let share = (1u32 << stream.copies.len()) as f32;
            let half = stream.width / share / 2.0;
            if half >= Self::NARROWEST {
                let size = (half.ceil() as u32 + 2, height);
                let place = RectF::new(0.5, 0.0, picture.size.0 as f32 / 2.0, height as f32);
                next = Some(renderer.paint_photo(size, 1.0, |canvas| {
                    let all = Strip {
                        rows: (0, height),
                        place,
                        opacity: 1.0,
                    };
                    canvas.strips(&picture, &[all]);
                })?);
            }
            let light = sheen(half * 2.0);
            let light = renderer.upload((light.len() as u32 / 4, 1), &light);
            let light = light.ok_or(E_OUTOFMEMORY)?;
            stream.copies.push((picture, light));
        }
        Ok(stream)
    }

    /// Which copy has about as many pixels as a row has on the screen, or up to twice as
    /// many.
    fn copy_for(&self, width: f32) -> usize {
        let share = (self.width / width.max(1.0)).max(1.0);
        (share.log2() as usize).min(self.copies.len() - 1)
    }

    /// Where all pixels of a copy go, so that the seen ones are in a row.
    fn place(&self, copy: usize, row: &Row) -> RectF {
        let pixel = (1u32 << copy) as f32 * (row.right - row.left) / self.width;
        let count = self.copies[copy].0.size.0 as f32;
        RectF::new(row.left - pixel, row.top, count * pixel, row.height)
    }

    fn draw(&self, canvas: &Canvas, rows: &[Row], gloss: f32) {
        let copies = self.copies.iter().enumerate();
        let mut lights = Vec::new();
        for (index, (picture, light)) in copies {
            let rows = rows.iter();
            let rows = rows.filter(|row| self.copy_for(row.right - row.left) == index);
            let (mut strips, mut sheens) = (Vec::new(), Vec::new());
            for row in rows {
                let place = self.place(index, row);
                let deep = gloss * row.depth;
                strips.push(Strip {
                    rows: (row.from, row.to),
                    place,
                    opacity: 1.0 - MELTS * deep * deep,
                });
                sheens.push(Strip {
                    rows: (0, 1),
                    place,
                    opacity: gloss * (0.4 + 0.6 * row.depth),
                });
            }
            canvas.strips(picture, &strips);
            lights.push((light, sheens));
        }
        if gloss <= 0.0 {
            return; // Only a window in its place.
        }
        for (light, sheens) in lights {
            canvas.strips(light, &sheens);
        }
        let dark = faded(
            theme::GLASS_EDGE_DARK,
            gloss * RIM_DARK / theme::GLASS_EDGE_DARK.a,
        );
        canvas.trace(&outline(rows, 0.5), 1.0, dark);
        canvas.trace(&outline(rows, 1.5), 1.0, WHITE.with_alpha(RIM * gloss));
    }
}

impl GenieWindow {
    /// Gets everything ready for a window that will probably go, or come back. Nobody sees
    /// that before `start`, or `cover`. `dock` is above all of it.
    pub fn prepare(
        renderer: &Renderer,
        queue: Rc<EventQueue>,
        journey: Journey,
        dock: HWND,
    ) -> Result<Self> {
        let since = Instant::now();
        let place = &journey.place;
        let size = (place.width() as f32, place.height() as f32);
        let shot = snapshot::request(journey.window, size, CORNER * journey.dpi_scale);
        let bounds = place.union(journey.room);
        let bounds = bounds.intersection(&journey.monitor);
        let mut window = OverlayWindow::click_through(queue)?;
        window.is_no_full_screen_app();
        window.move_to(&bounds);
        window.place_above_apps(dock);
        let mut surface = renderer.create_surface(window.hwnd())?;
        // One DIP is one pixel here, as in the picture of the window.
        let (width, height) = (bounds.width() as u32, bounds.height() as u32);
        renderer.resize_surface(&mut surface, width, height, 96)?;
        // A new window needs up to 60 ms before it is on the screen. To light up what is
        // there already takes a frame.
        let opacity = 0.0;
        surface.set_opacity(opacity);
        window.set_visible(true);
        Ok(Self {
            funnel: Funnel {
                window: on_canvas(place, &bounds),
                icon: on_canvas(&journey.icon, &bounds),
            },
            flow: Flow::new(journey.direction),
            stage: Stage::Waiting,
            since,
            started: None,
            settled: None,
            covers: false,
            shown: None,
            is_late: false,
            shot: Some(shot),
            stream: None,
            is_real: false,
            is_new: false,
            is_drawn: false,
            opacity,
            bounds,
            surface,
            _window: window,
            journey,
        })
    }

    /// The button that minimizes the window is held down. Its picture is the same to the
    /// eye, so that is shown as soon as it is there, and nobody sees the window go.
    pub fn cover(&mut self) {
        self.covers = true;
    }

    /// The window has to go now, or to come back. `is_asked` is whether it does so already.
    pub fn start(&mut self, is_asked: bool) {
        let now = Instant::now();
        self.started = Some(now);
        self.settled = self.is_settled().then_some(now);
        self.flow.start(is_asked);
        let is_covered = self.shown.is_some_and(|shown| now - shown >= APPEARS);
        self.is_late = is_asked && !is_covered;
        if self.is_drawn && !self.is_late {
            self.show();
        }
        let (direction, is_late) = (self.flow.direction(), self.is_late);
        tracing::debug!(?direction, is_late, "a window flows");
    }

    /// What was drawn can be seen now.
    fn show(&mut self) {
        self.shown.get_or_insert_with(Instant::now);
        let opacity = self.flow.opacity();
        if std::mem::replace(&mut self.opacity, opacity) != opacity {
            self.surface.set_opacity(opacity);
        }
    }

    pub fn is_started(&self) -> bool {
        self.started.is_some()
    }

    /// Whether there is something to do with the next frame.
    pub fn needs_animation_tick(&self) -> bool {
        self.is_started() || self.stream.is_none()
    }

    /// The window that it is about.
    pub fn window_id(&self) -> WindowId {
        self.journey.window
    }

    pub fn direction(&self) -> Direction {
        self.flow.direction()
    }

    pub fn is_over(&self) -> bool {
        matches!(self.stage, Stage::Over)
    }

    /// The picture goes with the next frame, wherever it is.
    pub fn clear(&mut self) {
        let is_seen = self.shown.is_some();
        self.stage = if is_seen {
            Stage::Clearing(CLEARS)
        } else {
            Stage::Over
        };
        self.is_new = is_seen;
    }

    /// Whether the window has done what it should.
    fn is_settled(&self) -> bool {
        is_minimized(self.journey.window) == (self.flow.direction() == Direction::In)
    }

    /// What the window has to be told if its picture goes too soon.
    pub fn owed(&self) -> Option<Cue> {
        self.flow.owed()
    }

    /// The user wants the window back while it goes, or the other way round. Only after the
    /// start.
    pub fn turn(&mut self, direction: Direction) -> Option<Cue> {
        if direction == self.flow.direction() {
            return None;
        }
        self.settled = None;
        if matches!(self.stage, Stage::Holding(_) | Stage::Clearing(_)) {
            self.stage = Stage::Flowing;
        }
        self.flow.turn(direction)
    }

    /// Goes on by a frame. `icon` is where the icon is now, on the screen.
    pub fn tick(&mut self, renderer: &mut Renderer, dt: f32, icon: Option<RectPx>) -> Option<Cue> {
        if let Stage::Clearing(left) = self.stage {
            self.stage = left.checked_sub(1).map_or(Stage::Over, Stage::Clearing);
            self.is_new = !self.is_over();
            return None;
        }
        if let Some(icon) = icon {
            self.funnel.icon = on_canvas(&icon, &self.bounds);
        }
        if self.stream.is_none() {
            if !self.take_picture(renderer) {
                return None;
            }
            // Also before the start. So the first frame is there as soon as the window is.
            self.is_new = self.flow.direction() == Direction::In;
        }
        let started = self.started?;
        let is_settled = self.is_settled();
        self.settled = is_settled.then(|| self.settled.unwrap_or_else(Instant::now));
        let settled = self.settled.map(|settled| settled.elapsed());
        match self.stage {
            Stage::Waiting => {
                let is_free = match self.flow.direction() {
                    // Until it is gone, the picture has to be exactly above it.
                    Direction::In => settled.is_some_and(|settled| settled > LINGERS),
                    Direction::Out => true,
                };
                if self.is_late {
                    let missed = started.elapsed().as_secs_f32();
                    self.flow.join(missed, self.shown.is_some());
                    self.is_new = true;
                    self.stage = Stage::Flowing;
                } else if is_free {
                    self.stage = Stage::Flowing;
                } else if !is_settled && started.elapsed() > RESPONDS {
                    self.clear(); // The window has stayed.
                }
                return self.flow.covered();
            }
            Stage::Flowing => {
                let cue = self.flow.tick(dt);
                self.is_new = true;
                if self.flow.is_over() {
                    tracing::debug!(after = ?started.elapsed(), "it has arrived");
                    match self.flow.direction() {
                        Direction::In => self.clear(),
                        Direction::Out => self.stage = Stage::Holding(Instant::now()),
                    }
                }
                return cue;
            }
            Stage::Holding(since) => {
                let is_back = settled.is_some_and(|settled| settled > FIRST_PICTURE);
                if is_back || since.elapsed() > RESPONDS {
                    self.stage = Stage::Over;
                }
            }
            Stage::Clearing(_) | Stage::Over => {}
        }
        None
    }

    /// Returns whether there is something to show.
    fn take_picture(&mut self, renderer: &mut Renderer) -> bool {
        let answer = self.shot.as_ref().map(Receiver::try_recv);
        let shot = match answer {
            Some(Ok(shot)) => Some(shot),
            Some(Err(TryRecvError::Empty)) if self.since.elapsed() < PATIENCE => return false,
            _ => None,
        };
        self.shot = None;
        let picture = shot.and_then(|shot| renderer.upload(shot.size, &shot.bgra));
        self.is_real = picture.is_some();
        let picture = picture.map_or_else(|| self.paint_card(renderer), Ok);
        match picture.and_then(|picture| Stream::new(renderer, picture)) {
            Ok(stream) => self.stream = Some(stream),
            Err(error) => {
                tracing::warn!(%error, "no picture of a window to bend");
                self.stage = Stage::Over;
            }
        }
        self.stream.is_some()
    }

    /// The silhouette of a window that must not be copied, or that nobody has seen yet.
    fn paint_card(&self, renderer: &mut Renderer) -> Result<Photo> {
        const ICON: f32 = 72.0;
        let place = &self.journey.place;
        let (width, height) = (place.width() as f32, place.height() as f32);
        let s = self.journey.dpi_scale;
        let size = (place.width() as u32 + 2, place.height() as u32);
        let (key, name) = &self.journey.app;
        let title = &self.journey.title;
        renderer.paint_photo(size, s, |canvas| {
            let painter = Painter::new(canvas);
            let area = RectF::new(1.0, 0.0, width, height);
            let (ink, radius) = (painter.ink, CORNER * s);
            let canvas = painter.canvas;
            canvas.fill(&area, radius, ink.halo.with_alpha(0.5));
            canvas.fill(&area, radius, ink.film);
            canvas.rim(&area, radius, Rim::Dock);
            let side = (ICON * s).min(height * 0.4).min(width * 0.4);
            let icon = RectF::new(
                area.center_x() - side / 2.0,
                area.center_y() - side / 2.0 - 14.0 * s,
                side,
                side,
            );
            canvas.icon(key, name, &canvas.on_pixels(&icon), 1.0);
            let line = RectF::new(
                area.x + 12.0 * s,
                icon.bottom() + 8.0 * s,
                width - 24.0 * s,
                22.0 * s,
            );
            Painter::new(canvas).label(title, &line, TextAlign::Center, ink.primary);
        })
    }

    /// Draws a frame if there is something new. Returns whether it did.
    pub fn render(&mut self, renderer: &mut Renderer) -> Result<bool> {
        if !std::mem::take(&mut self.is_new) {
            return Ok(false);
        }
        let Some(stream) = &self.stream else {
            return Ok(false);
        };
        let rows = self.funnel.rows(self.flow.way(), stream.height);
        let gloss = self.flow.gloss();
        let is_empty = matches!(self.stage, Stage::Clearing(_));
        renderer.render(&mut self.surface, &[], 1.0, |canvas| {
            if !is_empty {
                stream.draw(canvas, &rows, gloss);
            }
        })?;
        self.is_drawn = true;
        if self.is_started() || (self.covers && self.is_real) {
            self.show();
        }
        Ok(true)
    }
}

/// The outline of the stream, so many pixels inside of its edge.
fn outline(rows: &[Row], inset: f32) -> Vec<(f32, f32)> {
    const STEP: usize = 6;
    let (Some(first), Some(last)) = (rows.first(), rows.last()) else {
        return Vec::new();
    };
    let ends = |row: &Row| (row.left + inset, row.right - inset);
    let top = (ends(first), first.top + inset);
    let bottom = (ends(last), last.top + last.height - inset);
    let between = rows.iter().step_by(STEP).skip(1);
    let sides: Vec<_> = between.map(|row| (ends(row), row.top)).collect();
    let sides = std::iter::once(top).chain(sides).chain([bottom]);
    let sides: Vec<_> = sides.collect();
    let left = sides.iter().map(|((left, _), y)| (*left, *y));
    let right = sides.iter().rev().map(|((_, right), y)| (*right, *y));
    left.chain(right).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::{live_test_lock, window_id, OleGuard};
    use crate::ui::theme::Ink;

    #[test]
    fn the_light_is_brightest_at_the_sides_and_ends_there() {
        let light = sheen(100.0);
        assert_eq!(light.len(), 102 * 4);
        let at = |x: usize| light[x * 4];
        assert_eq!((at(0), at(101)), (0, 0));
        assert!(at(1) > 90 && at(100) > 90);
        assert!(at(1) > 3 * at(50), "{} and {}", at(1), at(50));
        assert!(at(24) > at(50) + 15, "a second reflection");
        assert!(light.chunks(4).all(|pixel| pixel == [pixel[0]; 4]), "white");
        assert_eq!(sheen(40.5).len(), 43 * 4);
    }

    #[test]
    fn the_outline_goes_once_around_the_stream() {
        let funnel = Funnel {
            window: RectF::new(100.0, 50.0, 600.0, 400.0),
            icon: RectF::new(300.0, 700.0, 44.0, 44.0),
        };
        let rows = funnel.rows(0.4, 400);
        let outline = outline(&rows, 1.0);
        let (first, last) = (outline[0], outline[outline.len() - 1]);
        assert_eq!(first.1, last.1, "it begins and ends at the upper edge");
        assert_eq!((first.0, last.0), (rows[0].left + 1.0, rows[0].right - 1.0));
        let middle = outline.len() / 2;
        assert_eq!(outline[middle - 1].1, outline[middle].1, "the lower edge");
        assert!(outline[..middle]
            .windows(2)
            .all(|pair| pair[0].1 < pair[1].1));
        assert!(super::outline(&[], 1.0).is_empty());
    }

    /// A picture in which each pixel is another one, with an empty column at both sides.
    fn pattern(width: u32, height: u32) -> Vec<u8> {
        let pixel = |index: u32| {
            let (x, y) = (index % (width + 2), index / (width + 2));
            if x == 0 || x == width + 1 {
                [0; 4]
            } else {
                [(x * 7) as u8, (y * 5) as u8, (x + y) as u8, 255]
            }
        };
        (0..(width + 2) * height).flat_map(pixel).collect()
    }

    fn prepared(renderer: &Renderer, app: &OverlayWindow) -> GenieWindow {
        let icon = RectPx::new(100, 300, 144, 344);
        let journey = Journey {
            window: window_id(app.hwnd()),
            direction: Direction::In,
            place: RectPx::new(0, 0, 200, 120),
            icon,
            room: icon,
            monitor: RectPx::new(0, 0, 400, 400),
            dpi_scale: 1.0,
            app: ("notes".into(), "Notes".into()),
            title: "Garden".into(),
        };
        GenieWindow::prepare(renderer, Rc::default(), journey, app.hwnd()).unwrap()
    }

    /// Somebody clicks twice, and the second click comes before there is a picture.
    #[test]
    fn a_window_that_was_never_told_to_go_stays_where_it_is() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let app = OverlayWindow::click_through(Rc::default()).unwrap();
        let mut genie = prepared(&renderer, &app);
        assert!(!genie.is_started() && genie.owed().is_none());
        genie.start(false);
        assert_eq!(genie.owed(), Some(Cue::Leave));
        assert_eq!((genie.turn(Direction::Out), genie.owed()), (None, None));
        let start = Instant::now();
        while !genie.is_over() {
            assert_eq!(genie.tick(&mut renderer, 0.016, None), None);
            genie.render(&mut renderer).unwrap();
            assert!(start.elapsed() < Duration::from_secs(3), "it never ends");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A picture that has just been taken.
    fn shot() -> Receiver<Shot> {
        let (answer, receiver) = std::sync::mpsc::channel();
        let bgra = pattern(200, 120);
        let size = (202, 120);
        answer.send(Shot { size, bgra }).unwrap();
        receiver
    }

    /// While the button in its title bar is held, a window and its picture are the same to
    /// the eye. It goes below the picture then, and nobody sees that.
    #[test]
    fn a_picture_covers_its_window_while_the_button_is_held() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let app = OverlayWindow::click_through(Rc::default()).unwrap();

        // An icon on the dock is held. That may still become a drag.
        let mut genie = prepared(&renderer, &app);
        genie.shot = Some(shot());
        genie.tick(&mut renderer, 0.016, None);
        assert!(genie.render(&mut renderer).unwrap(), "it is ready");
        assert!(genie.shown.is_none() && !genie.needs_animation_tick());

        let mut genie = prepared(&renderer, &app);
        genie.cover();
        genie.shot = Some(shot());
        genie.tick(&mut renderer, 0.016, None);
        genie.render(&mut renderer).unwrap();
        assert!(genie.shown.is_some() && !genie.needs_animation_tick());
        std::thread::sleep(APPEARS);
        genie.start(true);
        assert!(!genie.is_late);
        // Nothing has come of it. Its glass has to be clean as well.
        genie.clear();
        assert!(!genie.is_over());

        // A card of glass is nothing like the window.
        let mut genie = prepared(&renderer, &app);
        genie.cover();
        genie.shot = None;
        genie.tick(&mut renderer, 0.016, None);
        genie.render(&mut renderer).unwrap();
        assert!(genie.stream.is_some() && genie.shown.is_none());
        genie.clear();
        assert!(genie.is_over(), "nobody has seen it");
    }

    /// Whoever taps on a touchpad lets go at once. The window has gone before there is a
    /// picture, and would only flash up again.
    #[test]
    fn a_picture_that_comes_too_late_is_never_a_whole_window() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let app = OverlayWindow::click_through(Rc::default()).unwrap();
        let mut genie = prepared(&renderer, &app);
        genie.cover();
        genie.shot = Some(shot());
        genie.start(true);
        assert!(genie.is_late && genie.shown.is_none());
        assert_eq!(genie.tick(&mut renderer, 0.016, None), None);
        assert!(genie.render(&mut renderer).unwrap() && genie.shown.is_some());
        assert!(matches!(genie.stage, Stage::Flowing));
        assert!(genie.flow.way() > 0.2 && genie.flow.opacity() < 0.5);

        // The dock itself lets a window go only below its picture.
        let mut genie = prepared(&renderer, &app);
        genie.shot = Some(shot());
        genie.start(false);
        assert!(!genie.is_late);
        assert_eq!(genie.tick(&mut renderer, 0.016, None), Some(Cue::Leave));
        assert!(matches!(genie.stage, Stage::Waiting));
        assert_eq!((genie.flow.way(), genie.flow.opacity()), (0.0, 1.0));
    }

    /// The glass of the dock would keep a trace of the picture if it went with its window.
    #[test]
    fn a_picture_goes_some_frames_before_its_window() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let app = OverlayWindow::click_through(Rc::default()).unwrap();
        let mut genie = prepared(&renderer, &app);
        genie.clear();
        assert!(genie.is_over(), "nobody has seen anything");

        let mut genie = prepared(&renderer, &app);
        genie.start(true);
        while genie.stream.is_none() {
            genie.tick(&mut renderer, 0.0, None);
            std::thread::sleep(Duration::from_millis(5));
        }
        genie.render(&mut renderer).unwrap();
        genie.clear();
        let mut empty = 0;
        while !genie.is_over() {
            assert_eq!(genie.tick(&mut renderer, 0.016, None), None);
            empty += u8::from(genie.render(&mut renderer).unwrap());
            assert!(empty <= CLEARS, "it never ends");
        }
        assert_eq!(empty, CLEARS);

        // Somebody wants the window back just then.
        genie.clear();
        genie.turn(Direction::Out);
        assert!(matches!(genie.stage, Stage::Flowing));
    }

    #[test]
    fn the_stream_begins_with_the_very_pixels_of_the_window() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let window = OverlayWindow::click_through(Rc::new(EventQueue::default())).unwrap();
        let mut surface = renderer.create_surface(window.hwnd()).unwrap();
        renderer.resize_surface(&mut surface, 500, 600, 96).unwrap();
        let (width, height) = (400, 300);
        let picture = renderer
            .upload((width + 2, height), &pattern(width, height))
            .unwrap();
        let stream = Stream::new(&mut renderer, picture).unwrap();
        let widths: Vec<u32> = stream.copies.iter().map(|copy| copy.0.size.0 - 2).collect();
        assert_eq!(widths, [400, 200, 100, 50]);
        assert_eq!(
            [400.0, 201.0, 200.0, 99.0, 1.0].map(|w| stream.copy_for(w)),
            [0, 0, 1, 2, 3]
        );

        let funnel = Funnel {
            window: RectF::new(40.0, 20.0, 400.0, 300.0),
            icon: RectF::new(300.0, 540.0, 44.0, 44.0),
        };
        let rows = funnel.rows(0.0, height);
        let frame = renderer.pixels(&surface, Ink::LIGHT, |canvas| {
            stream.draw(canvas, &rows, 0.0);
        });
        for (x, y) in (0..width)
            .step_by(13)
            .flat_map(|x| (0..height).map(move |y| (x, y)))
        {
            let expected = [(x + 1) * 7, y * 5, x + 1 + y, 255].map(|value| value as u8);
            let pixel = frame.at(40.0 + x as f32, 20.0 + y as f32);
            assert_eq!(pixel, expected, "at {x}, {y}");
        }
        for (x, y) in [(39.0, 100.0), (440.0, 100.0), (200.0, 19.0), (200.0, 320.0)] {
            assert_eq!(frame.at(x, y), [0; 4], "nothing beside it");
        }

        // On its way, there is no hole in it, and its sides are smooth.
        for way in [0.2, 0.5, 0.8] {
            let rows = funnel.rows(way, height);
            let frame = renderer.pixels(&surface, Ink::LIGHT, |canvas| {
                stream.draw(canvas, &rows, 0.0);
            });
            let last = rows.last().unwrap();
            let (top, bottom) = (
                rows[0].top.ceil() as usize,
                (last.top + last.height) as usize,
            );
            for y in top..bottom {
                let row = rows.iter().rfind(|row| row.top <= y as f32 + 0.5).unwrap();
                let at = |x: f32| frame.at(x, y as f32)[3];
                assert_eq!(at((row.left + row.right) / 2.0), 255, "at {way}, {y}");
                assert_eq!(at(row.left - 3.0), 0);
                assert_eq!(at(row.right + 3.0), 0);
            }
            let soft = frame.places(|pixel| pixel[3] > 0 && pixel[3] < 255);
            assert!(soft.len() > bottom - top, "{} at {way}", soft.len());
        }
    }

    #[test]
    fn a_part_of_a_picture_can_be_half_as_strong() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let window = OverlayWindow::click_through(Rc::new(EventQueue::default())).unwrap();
        let mut surface = renderer.create_surface(window.hwnd()).unwrap();
        renderer.resize_surface(&mut surface, 20, 20, 96).unwrap();
        let white = renderer.upload((4, 4), &[255; 64]).unwrap();
        let strip = |opacity: f32| Strip {
            rows: (0, 4),
            place: RectF::new(0.0, 0.0, 20.0, 20.0),
            opacity,
        };
        for (opacity, expected) in [(1.0, 255u8), (0.5, 128), (0.0, 0)] {
            let frame = renderer.pixels(&surface, Ink::LIGHT, |canvas| {
                canvas.strips(&white, &[strip(opacity)]);
            });
            let pixel = frame.at(10.0, 10.0);
            assert!(
                pixel.iter().all(|value| value.abs_diff(expected) <= 1),
                "{pixel:?}"
            );
        }
    }
}
