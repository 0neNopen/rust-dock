//! Glass surfaces: a live backdrop blur below Direct2D foreground content.
//!
//! `dwm.exe` samples and blurs the desktop behind each glass pane, so an idle
//! dock over a playing video costs this process nothing. The foreground swap
//! chain is presented only when something changed.

use std::collections::HashSet;
use std::mem::ManuallyDrop;
use std::rc::Rc;

use windows::core::{w, Interface, Result, BOOL, HSTRING};
use windows::System::DispatcherQueueController;
use windows::Win32::Foundation::{
    D2DERR_RECREATE_TARGET, DXGI_STATUS_OCCLUDED, E_INVALIDARG, E_UNEXPECTED, HMODULE, HWND,
};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED,
    D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT, D2D_POINT_2U, D2D_RECT_F, D2D_RECT_U, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap1, ID2D1BitmapBrush1, ID2D1DeviceContext, ID2D1DeviceContext3,
    ID2D1Factory, ID2D1Factory1, ID2D1LinearGradientBrush, ID2D1PathGeometry, ID2D1RenderTarget,
    ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_ALIASED,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_BRUSH_PROPERTIES1,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
    D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
    D2D1_BRUSH_PROPERTIES, D2D1_CAP_STYLE_ROUND, D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_EXTEND_MODE_CLAMP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
    D2D1_INTERPOLATION_MODE_LINEAR, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
    D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_LINE_JOIN_ROUND, D2D1_PRIMITIVE_BLEND_COPY, D2D1_PRIMITIVE_BLEND_SOURCE_OVER,
    D2D1_ROUNDED_RECT, D2D1_SPRITE_OPTIONS_NONE, D2D1_STROKE_STYLE_PROPERTIES,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS,
    D3D11_CREATE_DEVICE_SINGLETHREADED, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout, IDWriteTypography,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_LINE_SPACING_METHOD_UNIFORM,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_EMERGENCY_BREAK, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIAdapter, IDXGIDevice3, IDXGIFactory2, IDXGISurface, IDXGISwapChain1,
    DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET, DXGI_PRESENT,
    DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
    DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::System::WinRT::Composition::{ICompositorDesktopInterop, ICompositorInterop};
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DispatcherQueueOptions, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT,
};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION};
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionColorBrush, CompositionRoundedRectangleGeometry, Compositor, ContainerVisual,
    SpriteVisual,
};
use windows_numerics::{Matrix3x2, Vector2, Vector3};

use crate::config::Config;
use crate::core::dock_state::{DockState, DockTarget};
use crate::core::geometry::RectF;
use crate::core::power_state::Power;
use crate::platform::icons::IconImage;
use crate::platform::window::EventQueue;
use crate::ui::clock_face::DockClock;
use crate::ui::dock_layout::DockLayoutSnapshot;
use crate::ui::glass_effect::{Frost, FrostBrush};
use crate::ui::icons_vec::{Glyphs, Symbol, DIM, GRID};
use crate::ui::painter::Painter;
use crate::ui::shadow::PaneShadow;
use crate::ui::theme::{self, ColorRgba, GlassStyle, Ink, Layer};
use crate::ui::wave::straight_edge;

/// GPU memory allowed for app icons.
pub const BITMAP_BUDGET_BYTES: usize = 8 * 1024 * 1024;

/// A least-recently-used cache with a byte budget.
pub struct BitmapCache<T> {
    /// Least recently used first.
    entries: Vec<(String, T, usize)>,
    budget: usize,
}

impl<T> BitmapCache<T> {
    pub fn new(budget: usize) -> Self {
        Self {
            entries: Vec::new(),
            budget,
        }
    }

    /// Stores a value, replacing its predecessor and evicting old entries.
    /// Returns `false` when the value alone exceeds the budget.
    pub fn insert(&mut self, key: &str, value: T, bytes: usize) -> bool {
        self.remove(key);
        if bytes > self.budget {
            return false;
        }
        while self.bytes() + bytes > self.budget {
            self.entries.remove(0);
        }
        self.entries.push((key.to_owned(), value, bytes));
        true
    }

    pub fn get(&mut self, key: &str) -> Option<&T> {
        let index = self.entries.iter().position(|(k, ..)| k == key)?;
        self.entries[index..].rotate_left(1);
        self.entries.last().map(|(_, value, _)| value)
    }

    pub fn contains(&self, key: &str) -> bool {
        self.entries.iter().any(|(k, ..)| k == key)
    }

    pub fn remove(&mut self, key: &str) -> bool {
        let index = self.entries.iter().position(|(k, ..)| k == key);
        index.map(|i| self.entries.remove(i)).is_some()
    }

    /// Keeps only the values that are still wanted.
    pub fn retain(&mut self, is_wanted: impl Fn(&str) -> bool) {
        self.entries.retain(|(key, ..)| is_wanted(key));
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn bytes(&self) -> usize {
        self.entries.iter().map(|(.., bytes)| bytes).sum()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Whether an error means that every GPU resource must be created again.
pub fn is_device_lost(error: &windows::core::Error) -> bool {
    [
        DXGI_ERROR_DEVICE_REMOVED,
        DXGI_ERROR_DEVICE_RESET,
        DXGI_ERROR_DEVICE_HUNG,
        D2DERR_RECREATE_TARGET,
    ]
    .contains(&error.code())
}

/// Whether glass may be translucent: the "Transparency effects" switch in Windows
/// settings is on, and this is no remote session, where Windows itself draws
/// opaque surfaces as well.
fn transparency_enabled() -> bool {
    let mut value = 1u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: the out buffer matches the requested type and size.
    unsafe {
        let _ = RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("EnableTransparency"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        );
        value != 0 && GetSystemMetrics(SM_REMOTESESSION) == 0
    }
}

const fn d2d_color(color: ColorRgba) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: color.r,
        g: color.g,
        b: color.b,
        a: color.a,
    }
}

fn d2d_rect(rect: &RectF) -> D2D_RECT_F {
    D2D_RECT_F {
        left: rect.x,
        top: rect.y,
        right: rect.right(),
        bottom: rect.bottom(),
    }
}

fn bitmap_properties(
    dpi: f32,
    options: windows::Win32::Graphics::Direct2D::D2D1_BITMAP_OPTIONS,
) -> D2D1_BITMAP_PROPERTIES1 {
    D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: dpi,
        dpiY: dpi,
        bitmapOptions: options,
        ..Default::default()
    }
}

/// Everything that is lost together with the GPU device.
struct Gpu {
    context: ID2D1DeviceContext,
    solid: ID2D1SolidColorBrush,
    /// For `Rim::Dock` and `Rim::Control`.
    rims: [ID2D1LinearGradientBrush; 2],
    sheen: ID2D1LinearGradientBrush,
    /// White light that fades from the top to the bottom.
    gleam: ID2D1LinearGradientBrush,
    round_stroke: ID2D1StrokeStyle,
    glyphs: Glyphs,
    dxgi_factory: IDXGIFactory2,
    dxgi_device: IDXGIDevice3,
    d3d: ID3D11Device,
}

impl Gpu {
    fn new() -> Result<Self> {
        // SAFETY: standard device creation. Every out pointer is valid.
        unsafe {
            let d3d = Self::create_d3d(D3D_DRIVER_TYPE_HARDWARE)
                .or_else(|_| Self::create_d3d(D3D_DRIVER_TYPE_WARP))?;
            let dxgi_device: IDXGIDevice3 = d3d.cast()?;
            dxgi_device.SetMaximumFrameLatency(1)?;
            let adapter: IDXGIAdapter = dxgi_device.GetAdapter()?;
            let dxgi_factory: IDXGIFactory2 = adapter.GetParent()?;

            let factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let context = factory
                .CreateDevice(&dxgi_device)?
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            // ClearType needs an opaque background. Glass has none.
            context.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);

            let solid = context.CreateSolidColorBrush(&D2D1_COLOR_F::default(), None)?;
            let rims = [
                Self::vertical_gradient(&context, theme::GLASS_RIM)?,
                Self::vertical_gradient(&context, theme::GLASS_RIM_PILL_CONTROL)?,
            ];
            let sheen = Self::vertical_gradient(&context, theme::GLASS_SHEEN)?;
            let gleam = Self::vertical_gradient(&context, theme::GLASS_GLEAM)?;
            let d2d_factory: &ID2D1Factory = &factory;
            let round_stroke = d2d_factory.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 1.0,
                    ..Default::default()
                },
                None,
            )?;
            Ok(Self {
                context,
                solid,
                rims,
                sheen,
                gleam,
                round_stroke,
                glyphs: Glyphs::new(d2d_factory.clone()),
                dxgi_factory,
                dxgi_device,
                d3d,
            })
        }
    }

    /// A brush from the top through the middle to the bottom. `Canvas` sets its
    /// end points for each pane.
    unsafe fn vertical_gradient(
        context: &ID2D1DeviceContext,
        colors: [ColorRgba; 3],
    ) -> Result<ID2D1LinearGradientBrush> {
        let mut position = -0.5;
        let stops = colors.map(|color| {
            position += 0.5;
            D2D1_GRADIENT_STOP {
                position,
                color: d2d_color(color),
            }
        });
        let target: &ID2D1RenderTarget = context;
        let stops =
            target.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
        context.CreateLinearGradientBrush(
            &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES::default(),
            None,
            &stops,
        )
    }

    unsafe fn create_d3d(driver: D3D_DRIVER_TYPE) -> Result<ID3D11Device> {
        let mut device = None;
        D3D11CreateDevice(
            None::<&IDXGIAdapter>,
            driver,
            HMODULE::default(),
            // One thread draws a few quads. Driver worker threads would only
            // cost memory.
            D3D11_CREATE_DEVICE_BGRA_SUPPORT
                | D3D11_CREATE_DEVICE_SINGLETHREADED
                | D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )?;
        device.ok_or_else(|| E_UNEXPECTED.into())
    }
}

/// A color for the composition.
pub(super) fn color(color: ColorRgba) -> Color {
    let byte = |value: f32| (value * 255.0).round() as u8;
    Color {
        A: byte(color.a),
        R: byte(color.r),
        G: byte(color.g),
        B: byte(color.b),
    }
}

/// Where a pane is, in client pixels, and how it looks.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Placed {
    rect: RectF,
    radius: f32,
    tint: ColorRgba,
    /// Without a live blur, the pane is opaque.
    blurred: bool,
}

/// One rounded rectangle of blurred and tinted desktop.
struct GlassPane {
    container: ContainerVisual,
    geometry: CompositionRoundedRectangleGeometry,
    backdrop: SpriteVisual,
    tint: SpriteVisual,
    tint_brush: CompositionColorBrush,
    /// `None` while the pane is hidden.
    placed: Option<Placed>,
}

impl GlassPane {
    fn new(compositor: &Compositor, frost: Option<&FrostBrush>) -> Result<Self> {
        let container = compositor.CreateContainerVisual()?;
        let geometry = compositor.CreateRoundedRectangleGeometry()?;
        container.SetClip(&compositor.CreateGeometricClipWithGeometry(&geometry)?)?;

        let backdrop = compositor.CreateSpriteVisual()?;
        if let Some(frost) = frost {
            backdrop.SetBrush(&frost.as_brush()?)?;
        }
        let tint_brush = compositor.CreateColorBrush()?;
        let tint = compositor.CreateSpriteVisual()?;
        tint.SetBrush(&tint_brush)?;
        container.Children()?.InsertAtTop(&backdrop)?;
        container.Children()?.InsertAtTop(&tint)?;
        container.SetIsVisible(false)?;
        Ok(Self {
            container,
            geometry,
            backdrop,
            tint,
            tint_brush,
            placed: None,
        })
    }

    fn hide(&mut self) -> Result<()> {
        if self.placed.take().is_some() {
            self.container.SetIsVisible(false)?;
        }
        Ok(())
    }

    /// Shows the pane. Does nothing when it is there already, because every call
    /// into the composition makes DWM compose a new frame.
    fn place(&mut self, placed: Placed) -> Result<()> {
        if self.placed == Some(placed) {
            return Ok(());
        }
        let Placed {
            rect,
            radius,
            tint,
            blurred,
        } = placed;
        let tint = tint.with_alpha(theme::tint_opacity(tint.a, blurred));
        let size = Vector2 {
            X: rect.w,
            Y: rect.h,
        };
        self.container.SetOffset(Vector3 {
            X: rect.x,
            Y: rect.y,
            Z: 0.0,
        })?;
        self.container.SetSize(size)?;
        self.geometry.SetSize(size)?;
        self.geometry.SetCornerRadius(Vector2 {
            X: radius,
            Y: radius,
        })?;
        self.backdrop.SetSize(size)?;
        self.backdrop.SetIsVisible(blurred)?;
        self.tint.SetSize(size)?;
        self.tint_brush.SetColor(color(tint))?;
        self.container.SetIsVisible(true)?;
        self.placed = Some(placed);
        Ok(())
    }
}

/// Fields drop in order: the target refers to a buffer of the chain.
struct SwapChain {
    target: ID2D1Bitmap1,
    chain: IDXGISwapChain1,
}

impl SwapChain {
    /// Shows what was painted last, and may wait until the display has the frame
    /// before it.
    fn present(&self, waits: bool) -> Result<()> {
        // SAFETY: drawing has ended and the target is released.
        let status = unsafe { self.chain.Present(waits.into(), DXGI_PRESENT(0)) };
        if status == DXGI_STATUS_OCCLUDED {
            return Ok(());
        }
        status.ok()
    }
}

/// Something opaque that the glass above it blurs. The settings show their sample of
/// glass on it.
#[derive(Debug, Clone, Copy)]
pub struct Picture {
    pub rect: RectF,
    pub radius: f32,
    /// Paints it from its own top left corner, once for each size.
    pub paint: fn(&mut Canvas, (f32, f32)),
}

struct PictureLayer {
    visual: SpriteVisual,
    geometry: CompositionRoundedRectangleGeometry,
    _swap: SwapChain,
    /// In pixels.
    size: (u32, u32),
}

/// What an ordinary window shows. Its text is not on clear glass, so it has an ink
/// of its own.
#[derive(Debug, Clone, Copy)]
pub struct Dialog<'a> {
    pub glass: &'a [Glass],
    /// Between the first pane and the others.
    pub picture: Option<Picture>,
    pub ink: Ink,
}

/// The visual tree of one overlay window: glass panes below, content above.
///
/// It has as many panes as were ever drawn at once. All of them show the same
/// frost, whose blur follows the DPI and the settings.
pub struct GlassSurface {
    swap: Option<SwapChain>,
    size: (u32, u32),
    /// 0 until the first `resize_surface`.
    dpi: u32,
    foreground: SpriteVisual,
    panes: Vec<GlassPane>,
    picture: Option<PictureLayer>,
    /// `None` where the effect does not exist. Glass is opaque there.
    frost: Option<FrostBrush>,
    /// The blur of `frost`, in pixels.
    blur: f32,
    /// The glass blurs at least this much, in DIPs.
    least_blur: f32,
    /// The frost of the first pane of a dialog.
    dense_frost: Option<FrostBrush>,
    root: ContainerVisual,
    _target: DesktopWindowTarget,
}

impl GlassSurface {
    pub fn set_opacity(&self, opacity: f32) {
        let _ = self.root.SetOpacity(opacity);
    }

    /// Lets the text of the windows behind the glass dissolve, whatever the settings say.
    pub fn set_least_blur(&mut self, blur: f32) {
        self.least_blur = blur;
    }

    /// Detaches the content while the window is hidden, so that DWM has no
    /// backdrop to blur.
    pub fn set_shown(&self, shown: bool) {
        let _ = self.root.SetIsVisible(shown);
    }

    /// Drops the swap chain, which belongs to a lost device.
    pub fn invalidate(&mut self) {
        self.swap = None;
        self.picture = None;
    }

    fn dpi_scale(&self) -> f32 {
        self.dpi as f32 / 96.0
    }
}

/// How much light the edge of a pane catches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rim {
    Dock,
    /// The small panes of the Control Center.
    Control,
}

/// A glass pane to show, in DIPs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glass {
    pub rect: RectF,
    pub radius: f32,
    pub tint: ColorRgba,
    pub rim: Rim,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextStyle {
    /// Names and values.
    Label,
    /// What is written below or beside a label.
    Caption,
    /// The name of a page.
    Title,
    /// The same, in a small popover.
    Page,
    Headline,
    /// A number on the cards of the flip clock.
    Flip,
    /// The same on the dock, with the date below the cards and without it.
    DockFlipSmall,
    DockFlipLarge,
    /// The two lines of the clock on the dock.
    Time,
    Date,
    /// Text that is typed.
    Input,
    /// A picture in its own colors.
    Emoji,
    /// A face that is made of letters.
    Kaomoji,
    /// A single character that no keyboard has.
    Sign,
    /// The name below an icon. It and the next one are the only texts that go on in a
    /// second line.
    App,
    /// The whole name of something, in large letters.
    FullName,
}

impl TextStyle {
    pub fn size(self) -> f32 {
        match self {
            Self::Label => theme::FONT_SIZE_LABEL,
            Self::Caption => theme::FONT_SIZE_CAPTION,
            Self::Title => theme::FONT_SIZE_TITLE,
            Self::Page => theme::FONT_SIZE_PAGE,
            Self::Headline => theme::FONT_SIZE_HEADLINE,
            Self::Flip => theme::FONT_SIZE_FLIP,
            Self::DockFlipSmall => theme::FONT_SIZE_FLIP_DOCK[0],
            Self::DockFlipLarge => theme::FONT_SIZE_FLIP_DOCK[1],
            Self::Time => theme::FONT_SIZE_TIME,
            Self::Date => theme::FONT_SIZE_DATE,
            Self::Input => theme::FONT_SIZE_INPUT,
            Self::Emoji => theme::FONT_SIZE_EMOJI,
            Self::Kaomoji => theme::FONT_SIZE_KAOMOJI,
            Self::Sign => theme::FONT_SIZE_SIGN,
            Self::App => theme::FONT_SIZE_APP,
            Self::FullName => theme::FONT_SIZE_FULL_NAME,
        }
    }

    /// From one line to the next, for a text that may have two of them.
    fn line_height(self) -> Option<f32> {
        match self {
            Self::App => Some(theme::LINE_HEIGHT_APP),
            Self::FullName => Some(theme::LINE_HEIGHT_FULL_NAME),
            _ => None,
        }
    }
}

/// What the zones of the island show.
#[derive(Debug, Clone, PartialEq)]
pub struct IslandContent {
    /// Wi-Fi, volume and the Control Center.
    pub controls: [Symbol; 3],
    pub power: Power,
    /// The battery has its percentage beside it.
    pub shows_percent: bool,
    pub clock: DockClock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAlign {
    Center,
    Leading,
    Trailing,
}

/// Whether a text has emoji, but not so many that their colors would take too long.
/// Direct2D needs up to 25 ms for each one that it has not drawn before.
fn has_few_emoji(text: &str) -> bool {
    const FEW: usize = 8;
    let is_emoji = |c: &char| matches!(c, '\u{2600}'..='\u{27bf}' | '\u{1f000}'..='\u{1faff}');
    (1..=FEW).contains(&text.chars().filter(is_emoji).count())
}

/// Lays out text. Formats are kept, because every frame needs the same few.
struct Fonts {
    formats: Vec<((TextStyle, TextAlign, f32), IDWriteTextFormat)>,
    /// Digits of equal width: a number that changes does not move its neighbors.
    tabular: Option<IDWriteTypography>,
    family: HSTRING,
    dwrite: IDWriteFactory,
}

impl Fonts {
    fn new() -> Result<Self> {
        // SAFETY: plain calls. A font without the feature draws its own digits.
        unsafe {
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let tabular = dwrite.CreateTypography().and_then(|typography| {
                typography.AddFontFeature(DWRITE_FONT_FEATURE {
                    nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                    parameter: 1,
                })?;
                Ok(typography)
            });
            Ok(Self {
                formats: Vec::new(),
                tabular: tabular.ok(),
                family: pick_font(&dwrite),
                dwrite,
            })
        }
    }

    fn format(
        &mut self,
        style: TextStyle,
        align: TextAlign,
        scale: f32,
    ) -> Result<IDWriteTextFormat> {
        /// More than the dock and a popover need, each at its own scale.
        const PLENTY: usize = 24;
        let key = (style, align, scale);
        if let Some((_, format)) = self.formats.iter().find(|(known, _)| *known == key) {
            return Ok(format.clone());
        }
        // Regular strokes are too thin above a bright window.
        let (family, weight) = if style == TextStyle::Emoji {
            (HSTRING::from(theme::FONT_EMOJI), DWRITE_FONT_WEIGHT_NORMAL)
        } else {
            (self.family.clone(), DWRITE_FONT_WEIGHT_MEDIUM)
        };
        // SAFETY: both strings outlive the call.
        let format = unsafe {
            let format = self.dwrite.CreateTextFormat(
                &family,
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                style.size() * scale,
                w!(""),
            )?;
            format.SetTextAlignment(match align {
                TextAlign::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                TextAlign::Leading => DWRITE_TEXT_ALIGNMENT_LEADING,
                TextAlign::Trailing => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            if let Some(line) = style.line_height() {
                let line = line * scale;
                format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
                format.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK)?;
                format.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, line, line * 0.8)?;
            } else {
                format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            }
            let ellipsis = self.dwrite.CreateEllipsisTrimmingSign(&format)?;
            format.SetTrimming(
                &DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    ..Default::default()
                },
                &ellipsis,
            )?;
            format
        };
        if self.formats.len() >= PLENTY {
            // Left over from another scale.
            self.formats.clear();
        }
        self.formats.push((key, format.clone()));
        Ok(format)
    }

    /// One line of text in a box, cut off with an ellipsis.
    fn layout(
        &mut self,
        text: &str,
        style: TextStyle,
        align: TextAlign,
        scale: f32,
        (width, height): (f32, f32),
    ) -> Result<IDWriteTextLayout> {
        let format = self.format(style, align, scale)?;
        let text: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: the range covers the text that was just passed.
        unsafe {
            let layout = self
                .dwrite
                .CreateTextLayout(&text, &format, width, height)?;
            if let Some(tabular) = &self.tabular {
                let length = text.len() as u32;
                let everything = DWRITE_TEXT_RANGE {
                    startPosition: 0,
                    length,
                };
                layout.SetTypography(tabular, everything)?;
            }
            Ok(layout)
        }
    }

    /// Width of a line of text in DIPs.
    fn width(&mut self, text: &str, style: TextStyle, scale: f32) -> f32 {
        const WIDE: (f32, f32) = (4096.0, 64.0);
        let mut metrics = DWRITE_TEXT_METRICS::default();
        let layout = self.layout(text, style, TextAlign::Leading, scale, WIDE);
        // SAFETY: valid out pointer.
        match layout.and_then(|layout| unsafe { layout.GetMetrics(&mut metrics) }) {
            Ok(()) => metrics.widthIncludingTrailingWhitespace.ceil() + 1.0,
            Err(_) => text.chars().count() as f32 * style.size() * 0.6 * scale,
        }
    }
}

/// A small picture on the GPU, for as long as this exists.
pub struct Photo {
    bitmap: ID2D1Bitmap1,
    brush: ID2D1BitmapBrush1,
    /// In pixels.
    pub size: (u32, u32),
}

/// Some rows of a picture, and where they are drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Strip {
    /// The first row, and the one after the last.
    pub rows: (u32, u32),
    pub place: RectF,
    pub opacity: f32,
}

impl Strip {
    fn part(&self, photo: &Photo) -> D2D_RECT_U {
        let (top, bottom) = self.rows;
        D2D_RECT_U {
            left: 0,
            top,
            right: photo.size.0,
            bottom: bottom.min(photo.size.1),
        }
    }

    /// What its pixels are multiplied with.
    fn shade(&self) -> D2D1_COLOR_F {
        D2D1_COLOR_F {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: self.opacity,
        }
    }
}

/// `None` if the pixels are no picture of this size, or the GPU has no room.
fn upload(context: &ID2D1DeviceContext, size: (u32, u32), bgra: &[u8]) -> Option<Photo> {
    let row = size.0.checked_mul(4)?;
    if size.1 == 0 || bgra.len() != row as usize * size.1 as usize {
        return None;
    }
    let properties = bitmap_properties(96.0, D2D1_BITMAP_OPTIONS_NONE);
    let (width, height) = size;
    // SAFETY: the pixels cover `height` rows of `row` bytes.
    let bitmap = unsafe {
        let size = D2D_SIZE_U { width, height };
        context.CreateBitmap(size, Some(bgra.as_ptr().cast()), row, &properties)
    };
    photo_of(context, bitmap.ok()?, size).ok()
}

fn photo_of(context: &ID2D1DeviceContext, bitmap: ID2D1Bitmap1, size: (u32, u32)) -> Result<Photo> {
    let look = D2D1_BITMAP_BRUSH_PROPERTIES1 {
        extendModeX: D2D1_EXTEND_MODE_CLAMP,
        extendModeY: D2D1_EXTEND_MODE_CLAMP,
        interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
    };
    // SAFETY: the bitmap belongs to the device of the context.
    let brush = unsafe { context.CreateBitmapBrush(&bitmap, Some(&look), None)? };
    Ok(Photo {
        bitmap,
        brush,
        size,
    })
}

/// Many small pictures of the same size, side by side in one bitmap. A bitmap for each of
/// them would take much more memory of the GPU.
pub struct Sheet {
    bitmap: ID2D1Bitmap1,
    /// The side of a picture, in pixels.
    side: u32,
}

impl Sheet {
    /// The side of the whole bitmap, which takes a megabyte.
    const WHOLE: u32 = 512;

    fn columns(side: u32) -> u32 {
        (Self::WHOLE / side).max(1)
    }

    /// How many pictures with this side fit on a sheet.
    pub fn room(side: u32) -> usize {
        (Self::columns(side) as usize).pow(2)
    }

    /// The place of a picture, in pixels.
    fn area(side: u32, index: usize) -> D2D_RECT_U {
        let (index, columns) = (index as u32, Self::columns(side));
        let (left, top) = (index % columns * side, index / columns * side);
        D2D_RECT_U {
            left,
            top,
            right: left + side,
            bottom: top + side,
        }
    }

    /// All pixels of a sheet with these pictures, from the first place on.
    fn filled(side: u32, pictures: &[&[[u8; 4]]]) -> Vec<[u8; 4]> {
        let (line, side) = (Self::WHOLE.max(side) as usize, side as usize);
        let mut whole = vec![[0; 4]; line * line];
        for (index, picture) in pictures.iter().enumerate() {
            let area = Self::area(side as u32, index);
            let start = area.top as usize * line + area.left as usize;
            for (row, pixels) in picture.chunks_exact(side).enumerate() {
                whole[start + row * line..][..side].copy_from_slice(pixels);
            }
        }
        whole
    }
}

/// Owns the GPU device, the icon bitmaps and the composition thread context.
pub struct Renderer {
    bitmaps: BitmapCache<ID2D1Bitmap1>,
    missing: HashSet<String>,
    fonts: Fonts,
    gpu: Gpu,
    style: GlassStyle,
    /// See `set_dark_ink`.
    dark: f32,
    /// See `set_waiting`.
    waits: bool,
    transparency: bool,
    /// `None` when Windows cannot create the effect.
    frost: Option<Frost>,
    compositor: Compositor,
    /// Composition commits from this queue. It must outlive the compositor.
    _queue: DispatcherQueueController,
}

impl Renderer {
    /// Requires COM on this thread, which must pump messages.
    pub fn new() -> Result<Self> {
        // SAFETY: the options are fully initialized.
        let queue = unsafe {
            CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_NONE,
            })?
        };
        let compositor = Compositor::new()?;
        Ok(Self {
            bitmaps: BitmapCache::new(BITMAP_BUDGET_BYTES),
            missing: HashSet::new(),
            fonts: Fonts::new()?,
            gpu: Gpu::new()?,
            style: GlassStyle::of(&Config::default()),
            dark: 0.0,
            waits: true,
            transparency: transparency_enabled(),
            frost: Frost::new(&compositor)
                .map_err(|error| tracing::warn!(%error, "no live backdrop, glass is opaque"))
                .ok(),
            compositor,
            _queue: queue,
        })
    }

    /// Changes the look of all glass. Each surface follows with its next frame,
    /// without a new window, swap chain or effect.
    pub fn set_style(&mut self, style: GlassStyle) {
        self.style = style;
    }

    pub fn style(&self) -> &GlassStyle {
        &self.style
    }

    /// How dark the light behind the glass wants the ink of what is drawn next, from 0
    /// to 1. Each window has its own light.
    pub fn set_dark_ink(&mut self, dark: f32) {
        self.dark = dark;
    }

    /// Whether the ink depends on the light behind the glass.
    pub fn follows_light(&self) -> bool {
        self.style.follows_light(self.is_clear())
    }

    /// The ink on everything that shows the desktop.
    pub fn ink(&self) -> Ink {
        self.style.ink(self.is_clear(), self.dark)
    }

    /// The light and the dark ink, for a pane that has both. They are the same if the
    /// settings want only one.
    pub fn inks(&self) -> [Ink; 2] {
        [0.0, 1.0].map(|dark| self.style.ink(self.is_clear(), dark))
    }

    /// Whether glass shows the desktop at all.
    fn is_clear(&self) -> bool {
        self.transparency && self.frost.is_some()
    }

    /// Every window that is drawn waits for the display. Where several are drawn for
    /// the same frame, only the last one should, or they would share its rate.
    pub fn set_waiting(&mut self, waits: bool) {
        self.waits = waits;
    }

    /// Replaces a lost device. Surfaces must be resized and icons uploaded
    /// again afterwards.
    pub fn recover(&mut self) -> Result<()> {
        self.bitmaps.clear();
        self.gpu = Gpu::new()?;
        Ok(())
    }

    /// Re-reads system settings that affect glass.
    pub fn refresh_settings(&mut self) {
        self.transparency = transparency_enabled();
    }

    /// Releases memory that the driver keeps for faster drawing.
    pub fn trim(&self) {
        // SAFETY: no drawing is in progress on this single-threaded device.
        unsafe {
            // Direct3D frees what was released only with the next flush.
            if let Ok(context) = self.gpu.d3d.GetImmediateContext() {
                context.Flush();
            }
            self.gpu.dxgi_device.Trim();
        }
    }

    pub fn create_surface(&self, window: HWND) -> Result<GlassSurface> {
        let target = create_window_target(&self.compositor, window)?;
        let root = self.compositor.CreateContainerVisual()?;
        target.SetRoot(&root)?;
        let foreground = self.compositor.CreateSpriteVisual()?;
        root.Children()?.InsertAtTop(&foreground)?;
        Ok(GlassSurface {
            swap: None,
            size: (0, 0),
            dpi: 0,
            foreground,
            panes: Vec::new(),
            picture: None,
            frost: self.frost_brush(),
            blur: 0.0,
            least_blur: 0.0,
            dense_frost: None,
            root,
            _target: target,
        })
    }

    /// The same for an ordinary window, whose first pane is frosted more.
    pub fn create_dialog_surface(&self, window: HWND) -> Result<GlassSurface> {
        let mut surface = self.create_surface(window)?;
        surface.dense_frost = self.frost_brush();
        Ok(surface)
    }

    pub(super) fn frost_brush(&self) -> Option<FrostBrush> {
        let brush = self.frost.as_ref()?.brush(&self.compositor);
        brush
            .map_err(|error| tracing::warn!(%error, "no live backdrop, glass is opaque"))
            .ok()
    }

    pub(super) fn compositor(&self) -> &Compositor {
        &self.compositor
    }

    /// Makes shapes that do not depend on the device.
    pub(super) fn factory(&self) -> Result<ID2D1Factory> {
        // SAFETY: a plain call.
        unsafe { self.gpu.context.GetFactory() }
    }

    /// The tint of the glass of the dock, and how many pixels it blurs. `None` where it is
    /// opaque.
    pub(super) fn dock_glass(&self, dpi_scale: f32) -> (ColorRgba, Option<f32>) {
        let (tint, is_clear) = (self.style.tint, self.is_clear());
        let tint = tint.with_alpha(theme::tint_opacity(tint.a, is_clear));
        (tint, is_clear.then_some(self.style.blur * dpi_scale))
    }

    /// A shadow for the panes of one window, in its own click-through window.
    pub fn create_shadow(&self, queue: Rc<EventQueue>) -> Result<PaneShadow> {
        PaneShadow::new(&self.compositor, queue)
    }

    /// Gives the surface a swap chain of the given pixel size.
    pub fn resize_surface(
        &self,
        surface: &mut GlassSurface,
        width: u32,
        height: u32,
        dpi: u32,
    ) -> Result<()> {
        if surface.swap.is_some() && surface.size == (width, height) && surface.dpi == dpi {
            return Ok(());
        }
        surface.swap = None;
        let size = (width.max(1), height.max(1));
        surface.swap = Some(self.create_swap_chain(&surface.foreground, size, dpi)?);
        surface.size = size;
        surface.dpi = dpi;
        Ok(())
    }

    /// Lets a visual show a new swap chain of the given pixel size.
    fn create_swap_chain(
        &self,
        visual: &SpriteVisual,
        (width, height): (u32, u32),
        dpi: u32,
    ) -> Result<SwapChain> {
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width,
            Height: height,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            ..Default::default()
        };
        // SAFETY: Direct3D 11 always exposes the current back buffer as buffer
        // 0, so one target bitmap serves every frame.
        let (chain, target, composed) = unsafe {
            let chain =
                self.gpu
                    .dxgi_factory
                    .CreateSwapChainForComposition(&self.gpu.d3d, &desc, None)?;
            let buffer: IDXGISurface = chain.GetBuffer(0)?;
            let options = D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW;
            let target = self.gpu.context.CreateBitmapFromDxgiSurface(
                &buffer,
                Some(&bitmap_properties(dpi as f32, options)),
            )?;
            let interop: ICompositorInterop = self.compositor.cast()?;
            let composed = interop.CreateCompositionSurfaceForSwapChain(&chain)?;
            (chain, target, composed)
        };
        let brush = self.compositor.CreateSurfaceBrushWithSurface(&composed)?;
        visual.SetBrush(&brush)?;
        visual.SetSize(Vector2 {
            X: width as f32,
            Y: height as f32,
        })?;
        Ok(SwapChain { target, chain })
    }

    /// Room for pictures that are this wide and high, with some of them in it already. All
    /// of these go to the GPU at once.
    pub fn sheet(&self, side: u32, pictures: &[&[[u8; 4]]]) -> Result<Sheet> {
        let is_fit = |picture: &&[[u8; 4]]| picture.len() == (side as usize).pow(2);
        if pictures.len() > Sheet::room(side) || !pictures.iter().all(is_fit) {
            return Err(E_INVALIDARG.into());
        }
        let whole = Sheet::filled(side, pictures);
        let bitmap = self.square(Sheet::WHOLE.max(side), &whole)?;
        Ok(Sheet { bitmap, side })
    }

    /// Brings one more picture to its place. See `Canvas::upload` for the pixels.
    ///
    /// It takes the way through a bitmap of its own. If the pixels went to the sheet
    /// directly, hundreds of them would make the driver keep 8 MB more for itself.
    pub fn put(&self, sheet: &Sheet, index: usize, bgra: &[[u8; 4]]) -> Result<()> {
        if index >= Sheet::room(sheet.side) {
            return Err(E_INVALIDARG.into());
        }
        let area = Sheet::area(sheet.side, index);
        let place = D2D_POINT_2U {
            x: area.left,
            y: area.top,
        };
        let picture = self.square(sheet.side, bgra)?;
        // SAFETY: both belong to this device, and the place is a part of the sheet.
        unsafe { sheet.bitmap.CopyFromBitmap(Some(&place), &picture, None) }
    }

    /// A bitmap with `side` rows of `side` pixels each.
    fn square(&self, side: u32, bgra: &[[u8; 4]]) -> Result<ID2D1Bitmap1> {
        if bgra.len() != (side as usize).pow(2) {
            return Err(E_INVALIDARG.into());
        }
        let size = D2D_SIZE_U {
            width: side,
            height: side,
        };
        let properties = bitmap_properties(96.0, D2D1_BITMAP_OPTIONS_NONE);
        let pixels = Some(bgra.as_ptr().cast());
        // SAFETY: all rows are there, as was just checked.
        unsafe {
            let context = &self.gpu.context;
            context.CreateBitmap(size, pixels, side * 4, &properties)
        }
    }

    /// Stores an icon. `None` marks the app as having no usable icon.
    pub fn upload_icon(&mut self, key: &str, image: Option<&IconImage>) -> Result<()> {
        let Some(image) = image else {
            self.missing.insert(key.to_owned());
            return Ok(());
        };
        let expected = (image.width as usize)
            .checked_mul(image.height as usize)
            .and_then(|pixels| pixels.checked_mul(4));
        if image.bgra.is_empty() || expected != Some(image.bgra.len()) {
            return Err(E_INVALIDARG.into());
        }
        // SAFETY: the pixel buffer covers `height` rows of `width * 4` bytes.
        let bitmap = unsafe {
            self.gpu.context.CreateBitmap(
                D2D_SIZE_U {
                    width: image.width,
                    height: image.height,
                },
                Some(image.bgra.as_ptr().cast()),
                image.width * 4,
                &bitmap_properties(96.0, D2D1_BITMAP_OPTIONS_NONE),
            )?
        };
        self.missing.remove(key);
        self.bitmaps.insert(key, bitmap, image.bgra.len());
        Ok(())
    }

    /// Whether the icon was uploaded or is known not to exist.
    pub fn has_icon(&self, key: &str) -> bool {
        self.bitmaps.contains(key) || self.missing.contains(key)
    }

    pub fn remove_icon(&mut self, key: &str) {
        self.bitmaps.remove(key);
        self.missing.remove(key);
    }

    /// Frees all icons but the ones that are still wanted.
    pub fn retain_icons(&mut self, is_wanted: impl Fn(&str) -> bool) {
        self.bitmaps.retain(&is_wanted);
        self.missing.retain(|key| is_wanted(key));
    }

    pub fn clear_icons(&mut self) {
        self.bitmaps.clear();
        self.missing.clear();
    }

    /// Width of a line of text at scale 1, in DIPs.
    pub fn measure(&mut self, text: &str, style: TextStyle) -> f32 {
        self.fonts.width(text, style, 1.0)
    }

    /// Shows exactly the panes in `glass` and presents what `paint` draws above
    /// them. `scale` is the UI scale of text and pens.
    pub fn render(
        &mut self,
        surface: &mut GlassSurface,
        glass: &[Glass],
        scale: f32,
        paint: impl FnOnce(&mut Canvas),
    ) -> Result<()> {
        self.place_glass(surface, glass)?;
        let ink = self.style.ink(self.is_blurred(surface), self.dark);
        let swap = surface.swap.as_ref().ok_or(E_UNEXPECTED)?;
        self.paint(&swap.target, surface.dpi, ink, scale, paint)?;
        swap.present(self.waits)
    }

    /// The same for an ordinary window. Its size does not follow that of the dock.
    pub fn render_dialog(
        &mut self,
        surface: &mut GlassSurface,
        dialog: &Dialog,
        paint: impl FnOnce(&mut Canvas),
    ) -> Result<()> {
        self.place_glass(surface, dialog.glass)?;
        self.place_picture(surface, dialog.picture.as_ref())?;
        let swap = surface.swap.as_ref().ok_or(E_UNEXPECTED)?;
        self.paint(&swap.target, surface.dpi, dialog.ink, 1.0, paint)?;
        swap.present(self.waits)
    }

    fn place_picture(
        &mut self,
        surface: &mut GlassSurface,
        picture: Option<&Picture>,
    ) -> Result<()> {
        let layers = surface.root.Children()?;
        let Some(picture) = picture else {
            if let Some(layer) = surface.picture.take() {
                layers.Remove(&layer.visual)?;
            }
            return Ok(());
        };
        let dpi = surface.dpi_scale();
        // On the same pixels as the line that `Canvas::layer` draws around it.
        let place = picture.rect.rounded(dpi).to_px(dpi);
        let size = (place.width().max(1) as u32, place.height().max(1) as u32);
        if !matches!(&surface.picture, Some(layer) if layer.size == size) {
            if let Some(layer) = surface.picture.take() {
                layers.Remove(&layer.visual)?;
            }
            let visual = self.compositor.CreateSpriteVisual()?;
            let geometry = self.compositor.CreateRoundedRectangleGeometry()?;
            geometry.SetSize(Vector2 {
                X: size.0 as f32,
                Y: size.1 as f32,
            })?;
            let clip = self.compositor.CreateGeometricClipWithGeometry(&geometry)?;
            visual.SetClip(&clip)?;
            let swap = self.create_swap_chain(&visual, size, surface.dpi)?;
            let area = (size.0 as f32 / dpi, size.1 as f32 / dpi);
            self.paint(&swap.target, surface.dpi, Ink::LIGHT, 1.0, |canvas| {
                (picture.paint)(canvas, area);
            })?;
            swap.present(false)?;
            match surface.panes.first() {
                Some(base) => layers.InsertAbove(&visual, &base.container)?,
                None => layers.InsertAtBottom(&visual)?,
            }
            surface.picture = Some(PictureLayer {
                visual,
                geometry,
                _swap: swap,
                size,
            });
        }
        if let Some(layer) = &surface.picture {
            layer.visual.SetOffset(Vector3 {
                X: place.left as f32,
                Y: place.top as f32,
                Z: 0.0,
            })?;
            layer.geometry.SetCornerRadius(Vector2 {
                X: picture.radius * dpi,
                Y: picture.radius * dpi,
            })?;
        }
        Ok(())
    }

    /// Whether the glass of a surface shows the blurred desktop.
    fn is_blurred(&self, surface: &GlassSurface) -> bool {
        self.transparency && surface.frost.is_some()
    }

    fn place_glass(&self, surface: &mut GlassSurface, glass: &[Glass]) -> Result<()> {
        let (dpi, blurred) = (surface.dpi_scale(), self.is_blurred(surface));
        // Text on the desktop grows with the DPI, so the blur does as well.
        let blur = self.style.blur.max(surface.least_blur) * dpi;
        if let Some(frost) = surface.frost.as_ref().filter(|_| surface.blur != blur) {
            frost.set_blur(blur)?;
            if let Some(dense) = &surface.dense_frost {
                dense.set_blur(theme::DIALOG_BLUR * dpi)?;
            }
            surface.blur = blur;
        }
        while surface.panes.len() < glass.len() {
            let dense = surface.dense_frost.as_ref();
            let frost = dense.filter(|_| surface.panes.is_empty());
            let pane = GlassPane::new(&self.compositor, frost.or(surface.frost.as_ref()))?;
            let layers = surface.root.Children()?;
            layers.InsertBelow(&pane.container, &surface.foreground)?;
            surface.panes.push(pane);
        }
        let (used, unused) = surface.panes.split_at_mut(glass.len());
        for (pane, glass) in used.iter_mut().zip(glass) {
            let RectF { x, y, w, h } = glass.rect;
            pane.place(Placed {
                rect: RectF::new(x * dpi, y * dpi, w * dpi, h * dpi),
                radius: glass.radius * dpi,
                tint: glass.tint,
                blurred,
            })?;
        }
        unused.iter_mut().try_for_each(GlassPane::hide)
    }

    /// Brings a picture to the GPU, see `Canvas::upload`.
    pub fn upload(&self, size: (u32, u32), bgra: &[u8]) -> Option<Photo> {
        upload(&self.gpu.context, size, bgra)
    }

    /// Draws something that is not on the screen, but can be drawn there as a picture.
    /// Its canvas is in pixels.
    pub fn paint_photo(
        &mut self,
        size: (u32, u32),
        scale: f32,
        paint: impl FnOnce(&mut Canvas),
    ) -> Result<Photo> {
        let (width, height) = size;
        let properties = bitmap_properties(96.0, D2D1_BITMAP_OPTIONS_TARGET);
        // SAFETY: the properties are complete, and there are no pixels to read yet.
        let bitmap = unsafe {
            let size = D2D_SIZE_U { width, height };
            self.gpu.context.CreateBitmap(size, None, 0, &properties)?
        };
        self.paint(&bitmap, 96, self.ink(), scale, paint)?;
        photo_of(&self.gpu.context, bitmap, size)
    }

    fn paint(
        &mut self,
        target: &ID2D1Bitmap1,
        dpi: u32,
        ink: Ink,
        scale: f32,
        paint: impl FnOnce(&mut Canvas),
    ) -> Result<()> {
        let context = self.gpu.context.clone();
        // SAFETY: draw calls are enclosed by `BeginDraw` and `EndDraw`, and the
        // target belongs to the same device.
        unsafe {
            context.SetTarget(target);
            context.SetDpi(dpi as f32, dpi as f32);
            context.BeginDraw();
            context.Clear(Some(&D2D1_COLOR_F::default()));
            paint(&mut Canvas {
                gpu: &self.gpu,
                bitmaps: &mut self.bitmaps,
                missing: &self.missing,
                fonts: &mut self.fonts,
                ink,
                scale,
                dpi_scale: dpi as f32 / 96.0,
                place: Matrix3x2::identity(),
            });
            let ended = context.EndDraw(None, None);
            context.SetTarget(None);
            ended
        }
    }

    /// Draws the dock with the given content on its island. While music bends the glass, it
    /// is in a window of its own together with its upper edge, and only the rest is drawn.
    pub fn render_dock(
        &mut self,
        surface: &mut GlassSurface,
        state: &DockState,
        layout: &DockLayoutSnapshot,
        island: &IslandContent,
        is_bent: bool,
    ) -> Result<()> {
        let dpi = surface.dpi_scale();
        // Resting edges sit on whole pixels. Moving ones stay exact, because
        // rounding every frame would make them shiver. The wave moves nothing but
        // the app icons and their tooltip.
        let at_rest = !state.needs_animation_tick();
        let in_place = state.slide() == 0.0;
        let place = |rect: &RectF| if in_place { snap(rect, dpi) } else { *rect };
        let place_symbol = |rect: &RectF| {
            if in_place {
                rect.rounded(dpi)
            } else {
                *rect
            }
        };
        let place_icon = |rect: &RectF| {
            if at_rest {
                rect.rounded(dpi)
            } else {
                *rect
            }
        };
        let s = layout.scale;
        let pill = |rect: &RectF| Glass {
            rect: place(rect),
            radius: theme::DOCK_CORNER_RADIUS * s,
            tint: self.style.tint,
            rim: Rim::Dock,
        };
        let tooltip = layout.tooltip.as_ref().map(|rect| Glass {
            rect: if at_rest { snap(rect, dpi) } else { *rect },
            radius: theme::TOOLTIP_RADIUS * s,
            tint: self.style.tooltip(),
            rim: Rim::Dock,
        });
        let pills: Vec<Glass> = layout.pills().iter().map(pill).collect();
        let mut glass = if is_bent { Vec::new() } else { pills.clone() };
        glass.extend(tooltip);
        let hovered = state.hovered().filter(|_| state.dragging().is_none());
        // A button is lit as long as what it opened.
        let opener = state.opener();
        let is_lit = |target| hovered == Some(target) || opener == Some(target);
        self.render(surface, &glass, s, |canvas| {
            let ink = canvas.ink();
            for pill in &pills {
                if is_bent {
                    canvas.open_glass(pill);
                } else {
                    canvas.glass(pill);
                }
            }
            for divider in &layout.dividers {
                canvas.separator(divider);
            }
            if let Some(slot) = &layout.launcher {
                if is_lit(DockTarget::Launcher) {
                    canvas.highlight(&place(slot), theme::BUTTON_RADIUS * s);
                }
                let inset = (theme::ICON_BASE_SIZE - theme::LAUNCHER_ICON_SIZE) / 2.0 * s;
                let symbol = place_symbol(&slot.inset(inset, inset));
                canvas.symbol(Symbol::Launcher, &symbol, ink.primary);
            }
            for zone in layout.island.iter().flat_map(|island| &island.zones) {
                if is_lit(zone.target) {
                    let inset = (theme::DOCK_CORNER_RADIUS - theme::BUTTON_RADIUS) * s;
                    let button = place(&zone.area.inset(inset, inset));
                    canvas.highlight(&button, theme::BUTTON_RADIUS * s);
                }
                let symbol = |canvas: &mut Canvas, symbol, rect: &RectF| {
                    canvas.symbol(symbol, &place_symbol(rect), ink.primary);
                };
                match (zone.target, zone.content.as_slice()) {
                    (DockTarget::Tray, [icon]) => symbol(canvas, Symbol::ChevronUp, icon),
                    (DockTarget::Clock, [room]) => {
                        Painter::new(canvas).dock_clock(room, &island.clock);
                    }
                    (DockTarget::Battery, [room]) => {
                        let mut painter = Painter::new(canvas);
                        painter.battery_with_text(room, &island.power, island.shows_percent);
                    }
                    (_, icons) => {
                        for (icon, control) in icons.iter().zip(island.controls) {
                            symbol(canvas, control, icon);
                        }
                    }
                }
            }
            if let Some(ring) = &layout.drop_ring {
                canvas.ring(&place_icon(ring));
            }
            for (index, item) in state.items().iter().enumerate() {
                let being_dragged = layout.drag_icon.is_some_and(|(i, _)| i == index);
                let opacity = if being_dragged { 0.3 } else { 1.0 };
                let icon = &layout.icons[index];
                let grows = icon.w * (state.bounce(item) - 1.0) / 2.0;
                let icon = place_icon(&icon.inset(-grows, -grows));
                canvas.icon(item.key(), item.name(), &icon, opacity);
                if let Some(dots) = &layout.dots[index] {
                    let color = if dots.focused {
                        ink.dot_active
                    } else {
                        ink.dot_running
                    };
                    let step = canvas.whole_pixels(dots.step);
                    for x in dots.centers(step) {
                        canvas.dot(x, dots.cy, dots.diameter, color);
                    }
                }
            }
            if let Some(indicator) = &layout.drop_indicator {
                canvas.mark(indicator, indicator.w / 2.0, ink.primary);
            }
            if let Some((index, rect)) = &layout.drag_icon {
                let item = &state.items()[*index];
                canvas.icon(item.key(), item.name(), rect, 0.95);
            }
            if let (Some(glass), Some(target)) = (&tooltip, state.tooltip()) {
                canvas.glass(glass);
                let text = glass.rect.inset(theme::TOOLTIP_PAD_X * s * 0.5, 0.0);
                let (style, align) = (TextStyle::Label, TextAlign::Center);
                canvas.text(state.label(target), &text, style, align, ink.primary);
            }
        })
    }
}

/// Attaches a composition tree to a window, which must outlive the target.
pub(crate) fn create_window_target(
    compositor: &Compositor,
    window: HWND,
) -> Result<DesktopWindowTarget> {
    // SAFETY: the window is alive. DWM detaches the target with the window.
    unsafe {
        compositor
            .cast::<ICompositorDesktopInterop>()?
            .CreateDesktopWindowTarget(window, true)
    }
}

fn pick_font(dwrite: &IDWriteFactory) -> HSTRING {
    let family = HSTRING::from(theme::FONT_FAMILY);
    let mut fonts = None;
    let (mut index, mut exists) = (0, BOOL(0));
    // SAFETY: valid out pointers. Any failure selects the fallback.
    unsafe {
        if dwrite.GetSystemFontCollection(&mut fonts, false).is_ok() {
            if let Some(fonts) = fonts {
                let _ = fonts.FindFamilyName(&family, &mut index, &mut exists);
            }
        }
    }
    if exists.as_bool() {
        family
    } else {
        HSTRING::from(theme::FONT_FALLBACK)
    }
}

/// Moves a glass pane to whole pixels: exactly those of its window region.
fn snap(rect: &RectF, dpi_scale: f32) -> RectF {
    let px = rect.to_px(dpi_scale);
    let dip = |v: i32| v as f32 / dpi_scale;
    RectF::new(dip(px.left), dip(px.top), dip(px.width()), dip(px.height()))
}

/// Drawing primitives in DIPs. Valid only inside `Renderer::render`.
pub struct Canvas<'a> {
    gpu: &'a Gpu,
    bitmaps: &'a mut BitmapCache<ID2D1Bitmap1>,
    missing: &'a HashSet<String>,
    fonts: &'a mut Fonts,
    ink: Ink,
    scale: f32,
    dpi_scale: f32,
    /// Where everything is drawn, from `transformed`.
    place: Matrix3x2,
}

fn inset_shape(rect: &RectF, radius: f32, inset: f32) -> D2D1_ROUNDED_RECT {
    let radius = (radius - inset).max(0.0);
    D2D1_ROUNDED_RECT {
        rect: d2d_rect(&RectF::new(
            rect.x + inset,
            rect.y + inset,
            rect.w - 2.0 * inset,
            rect.h - 2.0 * inset,
        )),
        radiusX: radius,
        radiusY: radius,
    }
}

/// Runs a vertical gradient from the top to the bottom of `rect`.
fn stretch(gradient: &ID2D1LinearGradientBrush, rect: &RectF) {
    // SAFETY: plain setters of a live brush.
    unsafe {
        gradient.SetStartPoint(Vector2 { X: 0.0, Y: rect.y });
        gradient.SetEndPoint(Vector2 {
            X: 0.0,
            Y: rect.bottom(),
        });
    }
}

// SAFETY: a canvas exists only between `BeginDraw` and `EndDraw`, and all of
// its resources belong to the device of the active context.
#[allow(clippy::undocumented_unsafe_blocks)]
impl Canvas<'_> {
    /// The colors that are readable on the glass of this window.
    pub fn ink(&self) -> Ink {
        self.ink
    }

    /// The UI scale of text and pens.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// How many pixels a DIP has.
    pub fn dpi_scale(&self) -> f32 {
        self.dpi_scale
    }

    /// Draws with another ink, at another scale.
    pub fn with(&mut self, ink: Ink, scale: f32, draw: impl FnOnce(&mut Self)) {
        let before = (self.ink, self.scale);
        (self.ink, self.scale) = (ink, scale);
        draw(self);
        (self.ink, self.scale) = before;
    }

    /// Draws somewhere else, or turned.
    pub fn transformed(&mut self, transform: Matrix3x2, draw: impl FnOnce(&mut Self)) {
        let before = self.place;
        self.place = transform * before;
        unsafe { self.gpu.context.SetTransform(&self.place) };
        draw(self);
        self.place = before;
        unsafe { self.gpu.context.SetTransform(&before) };
    }

    /// Draws everything as one picture that is not quite there, from 0 to 1.
    pub fn faded(&mut self, opacity: f32, draw: impl FnOnce(&mut Self)) {
        if opacity >= 1.0 {
            return draw(self);
        }
        const EVERYWHERE: f32 = 100_000.0;
        let layer = D2D1_LAYER_PARAMETERS1 {
            contentBounds: d2d_rect(&RectF::new(
                -EVERYWHERE,
                -EVERYWHERE,
                2.0 * EVERYWHERE,
                2.0 * EVERYWHERE,
            )),
            geometricMask: ManuallyDrop::new(None),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_ALIASED,
            maskTransform: Matrix3x2::identity(),
            opacity: opacity.max(0.0),
            opacityBrush: ManuallyDrop::new(None),
            layerOptions: D2D1_LAYER_OPTIONS1_NONE,
        };
        unsafe { self.gpu.context.PushLayer(&layer, None) };
        draw(self);
        unsafe { self.gpu.context.PopLayer() };
    }

    /// With the edges on whole pixels, where shapes and symbols are crisp.
    pub fn on_pixels(&self, rect: &RectF) -> RectF {
        rect.rounded(self.dpi_scale)
    }

    fn solid(&self, color: ColorRgba) -> &ID2D1SolidColorBrush {
        unsafe { self.gpu.solid.SetColor(&d2d_color(color)) };
        &self.gpu.solid
    }

    /// One device pixel or more, close to 1 DIP.
    fn hairline_width(&self) -> f32 {
        self.dpi_scale.round().max(1.0) / self.dpi_scale
    }

    pub fn fill(&self, rect: &RectF, radius: f32, color: ColorRgba) {
        let shape = D2D1_ROUNDED_RECT {
            rect: d2d_rect(rect),
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            self.gpu
                .context
                .FillRoundedRectangle(&shape, self.solid(color));
        }
    }

    /// The optics of a glass pane: its sheen and its rim.
    pub fn glass(&self, glass: &Glass) {
        self.sheen(&glass.rect, glass.radius);
        self.rim(&glass.rect, glass.radius, glass.rim);
    }

    /// The same without the straight part of the upper edge, between the round corners.
    fn open_glass(&mut self, glass: &Glass) {
        let Glass {
            rect, radius, rim, ..
        } = *glass;
        self.sheen(&rect, radius);
        let (dpi, depth) = (self.dpi_scale, 2.0 * self.hairline_width());
        let pixels = RectF::new(rect.x * dpi, rect.y * dpi, rect.w * dpi, rect.h * dpi);
        let edge = straight_edge(&pixels, radius * dpi);
        let (from, to) = (edge.start / dpi, edge.end / dpi);
        if from >= to {
            return self.rim(&rect, radius, rim);
        }
        for part in [
            RectF::new(rect.x, rect.y, from - rect.x, depth),
            RectF::new(to, rect.y, rect.right() - to, depth),
            RectF::new(rect.x, rect.y + depth, rect.w, rect.h - depth),
        ] {
            self.clipped(&part, |canvas| canvas.rim(&rect, radius, rim));
        }
    }

    /// Only the light that falls on glass, without its rim.
    pub fn sheen(&self, rect: &RectF, radius: f32) {
        let sheen = &self.gpu.sheen;
        let shape = inset_shape(rect, radius, 0.0);
        unsafe {
            stretch(sheen, rect);
            self.gpu.context.FillRoundedRectangle(&shape, sheen);
        }
    }

    /// The edge of glass. It is dark outside. Inside of that it catches light at the
    /// top and, more weakly, at the bottom.
    pub fn rim(&self, rect: &RectF, radius: f32, rim: Rim) {
        let width = self.hairline_width();
        self.outline(rect, radius, width, theme::GLASS_EDGE_DARK);
        let light = match rim {
            Rim::Dock => &self.gpu.rims[0],
            Rim::Control => &self.gpu.rims[1],
        };
        let shape = inset_shape(rect, radius, width * 1.5);
        unsafe {
            stretch(light, rect);
            let context = &self.gpu.context;
            context.DrawRoundedRectangle(&shape, light, width, None);
        }
    }

    /// A film of glass on the pane of a dialog. Its lines are on whole pixels.
    pub fn layer(&self, rect: &RectF, radius: f32, layer: &Layer) {
        let (rect, width) = (&self.on_pixels(rect), self.hairline_width());
        self.fill(rect, radius, layer.fill);
        self.outline(rect, radius, width, layer.line);
        if layer.gleam == 0.0 {
            return;
        }
        // On the line, or inside of a dark one. It ends together with the corners.
        let is_dark = layer.line.luminance() < 0.5;
        let shape = inset_shape(rect, radius, if is_dark { 1.5 } else { 0.5 } * width);
        let top = RectF::new(rect.x, rect.y, rect.w, radius);
        let gleam = &self.gpu.gleam;
        unsafe {
            stretch(gleam, &top);
            gleam.SetOpacity(layer.gleam);
            let context = &self.gpu.context;
            context.DrawRoundedRectangle(&shape, gleam, width, None);
        }
    }

    /// A vertical divider on whole pixels, engraved into the glass.
    pub fn separator(&self, rect: &RectF) {
        let width = self.hairline_width();
        let line = self.on_pixels(rect);
        let side = |x: f32| RectF::new(line.x + x, line.y, width, line.h);
        self.engrave([side(-width), side(0.0)]);
    }

    /// The same, from left to right.
    pub fn rule(&self, rect: &RectF) {
        let width = self.hairline_width();
        let line = self.on_pixels(rect);
        let side = |y: f32| RectF::new(line.x, line.y + y, line.w, width);
        self.engrave([side(-width), side(0.0)]);
    }

    fn engrave(&self, sides: [RectF; 2]) {
        for (side, color) in sides.iter().zip(theme::GLASS_SEPARATOR) {
            unsafe {
                self.gpu
                    .context
                    .FillRectangle(&d2d_rect(side), self.solid(color));
            }
        }
    }

    /// Marks the card under the pointer, on dark and on bright backgrounds.
    pub fn highlight(&self, rect: &RectF, radius: f32) {
        self.fill(rect, radius, theme::CARD_HIGHLIGHT);
        let width = self.hairline_width();
        let edge = inset_shape(rect, radius, width / 2.0);
        unsafe {
            let color = self.solid(theme::CARD_EDGE);
            self.gpu
                .context
                .DrawRoundedRectangle(&edge, color, width, None);
        }
    }

    /// A small mark on its shadow, which is slightly larger.
    pub fn mark(&self, rect: &RectF, radius: f32, color: ColorRgba) {
        let spread = theme::MARK_SHADOW_SPREAD;
        let shadow = RectF::new(
            rect.x - spread,
            rect.y - spread,
            rect.w + 2.0 * spread,
            rect.h + 2.0 * spread,
        );
        let below = self.ink.shadow(theme::MARK_SHADOW);
        self.fill(&shadow, radius + spread, below);
        self.fill(rect, radius, color);
    }

    /// The ring around an app that would open the files above it, like the rim of a lens.
    pub fn ring(&self, rect: &RectF) {
        let (radius, width) = (theme::DROP_RING_RADIUS, theme::DROP_RING_WIDTH);
        let (radius, width) = (radius * self.scale, width * self.scale);
        let film = self.ink.film;
        self.fill(
            rect,
            radius,
            film.with_alpha(film.a * theme::DROP_RING_FILM),
        );
        let spread = theme::MARK_SHADOW_SPREAD;
        let below = self.ink.shadow(theme::MARK_SHADOW);
        let shadow = rect.inset(-spread, -spread);
        self.outline(&shadow, radius + spread, width + 2.0 * spread, below);
        let ink = self.ink.primary;
        // Light shines, but a dark line of the same strength would be a thick outline.
        let strength = ink.a * (0.6 + 0.4 * ink.luminance());
        let light = theme::DROP_RING.map(|share| ink.with_alpha(strength * share));
        // It is seen so rarely that nobody keeps a brush for it.
        let Ok(light) = (unsafe { Gpu::vertical_gradient(&self.gpu.context, light) }) else {
            return;
        };
        let shape = inset_shape(rect, radius, width / 2.0);
        unsafe {
            stretch(&light, rect);
            let context = &self.gpu.context;
            context.DrawRoundedRectangle(&shape, &light, width, None);
        }
    }

    /// A few pixels as large squares in a round window, `side` of them in each row. What
    /// is transparent there stays open.
    pub fn magnified(&self, pixels: &[[u8; 4]], side: u32, disc: &RectF) {
        let zoom = disc.w / side as f32;
        let is_square = pixels.len() == side as usize * side as usize;
        if !is_square || zoom <= 0.0 {
            return;
        }
        let size = D2D_SIZE_U {
            width: side,
            height: side,
        };
        let look = D2D1_BITMAP_BRUSH_PROPERTIES1 {
            extendModeX: D2D1_EXTEND_MODE_CLAMP,
            extendModeY: D2D1_EXTEND_MODE_CLAMP,
            interpolationMode: D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
        };
        let place = D2D1_BRUSH_PROPERTIES {
            opacity: 1.0,
            transform: Matrix3x2 {
                M11: zoom,
                M12: 0.0,
                M21: 0.0,
                M22: zoom,
                M31: disc.x,
                M32: disc.y,
            },
        };
        let (context, properties) = (
            &self.gpu.context,
            bitmap_properties(96.0, D2D1_BITMAP_OPTIONS_NONE),
        );
        // The rows are as long as the bitmap needs them.
        let brush = unsafe {
            context
                .CreateBitmap(size, Some(pixels.as_ptr().cast()), side * 4, &properties)
                .and_then(|bitmap| context.CreateBitmapBrush(&bitmap, Some(&look), Some(&place)))
        };
        // Without memory for a few pixels, there is nothing to see in the window.
        if let Ok(brush) = brush {
            let shape = inset_shape(disc, disc.w / 2.0, 0.0);
            unsafe { context.FillRoundedRectangle(&shape, &brush) };
        }
    }

    /// Brings a picture to the GPU, with four bytes for each pixel: blue, green, red and
    /// alpha, multiplied with alpha. `None` if that fails.
    pub fn upload(&self, size: (u32, u32), bgra: &[u8]) -> Option<Photo> {
        upload(&self.gpu.context, size, bgra)
    }

    /// Draws many parts of a picture in one go. Their edges are not smoothed, so a picture
    /// needs an empty margin for that.
    pub fn strips(&self, photo: &Photo, strips: &[Strip]) {
        let count = strips.len() as u32;
        if count == 0 {
            return;
        }
        let places: Vec<_> = strips.iter().map(|strip| d2d_rect(&strip.place)).collect();
        let parts: Vec<_> = strips.iter().map(|strip| strip.part(photo)).collect();
        let shades: Vec<_> = strips.iter().map(Strip::shade).collect();
        let draw = || unsafe {
            let context: ID2D1DeviceContext3 = self.gpu.context.cast()?;
            let batch = context.CreateSpriteBatch()?;
            batch.AddSprites(
                count,
                places.as_ptr(),
                Some(parts.as_ptr()),
                Some(shades.as_ptr()),
                None,
                size_of::<D2D_RECT_F>() as u32,
                size_of::<D2D_RECT_U>() as u32,
                size_of::<D2D1_COLOR_F>() as u32,
                0,
            )?;
            // The only mode that it works with.
            context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
            let mode = D2D1_BITMAP_INTERPOLATION_MODE_LINEAR;
            let bitmap = &photo.bitmap;
            context.DrawSpriteBatch(&batch, 0, count, bitmap, mode, D2D1_SPRITE_OPTIONS_NONE);
            context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            Ok::<_, windows::core::Error>(())
        };
        if let Err(error) = draw() {
            tracing::warn!(%error, "cannot draw the parts of a picture");
        }
    }

    /// A line around a shape with these corners.
    pub fn trace(&self, corners: &[(f32, f32)], width: f32, color: ColorRgba) {
        let point = |&(x, y): &(f32, f32)| Vector2 { X: x, Y: y };
        let [first, rest @ ..] = corners else {
            return;
        };
        let rest: Vec<_> = rest.iter().map(point).collect();
        let draw = || unsafe {
            let context = &self.gpu.context;
            let path = context.GetFactory()?.CreatePathGeometry()?;
            let sink = path.Open()?;
            sink.BeginFigure(point(first), D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddLines(&rest);
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            context.DrawGeometry(&path, self.solid(color), width, None);
            Ok::<_, windows::core::Error>(())
        };
        let _ = draw(); // Without it, there is only a line less.
    }

    /// One of the pictures of a sheet, in the middle of `cell` and on whole pixels.
    pub fn stamp(&self, sheet: &Sheet, index: usize, cell: &RectF) {
        let (side, unit) = (sheet.side as f32, 1.0 / self.dpi_scale);
        let start = |middle: f32| (middle * self.dpi_scale - side / 2.0).round() * unit;
        let (x, y) = (start(cell.center_x()), start(cell.center_y()));
        let place = RectF::new(x, y, side * unit, side * unit);
        let from = Sheet::area(sheet.side, index);
        let from = D2D_RECT_F {
            left: from.left as f32,
            top: from.top as f32,
            right: from.right as f32,
            bottom: from.bottom as f32,
        };
        unsafe {
            self.gpu.context.DrawBitmap(
                &sheet.bitmap,
                Some(&d2d_rect(&place)),
                1.0,
                D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                Some(&from),
                None,
            );
        }
    }

    /// All of a picture, with round corners.
    pub fn photo(&self, photo: &Photo, rect: &RectF, radius: f32) {
        let place = Matrix3x2 {
            M11: rect.w / photo.size.0 as f32,
            M12: 0.0,
            M21: 0.0,
            M22: rect.h / photo.size.1 as f32,
            M31: rect.x,
            M32: rect.y,
        };
        let shape = inset_shape(rect, radius, 0.0);
        unsafe {
            photo.brush.SetTransform(&place);
            let context = &self.gpu.context;
            context.FillRoundedRectangle(&shape, &photo.brush);
        }
    }

    /// A shallow recess in the glass, for something that is off or empty.
    pub fn recess(&self, rect: &RectF, radius: f32) {
        self.fill(rect, radius, self.ink.film);
        let width = self.hairline_width();
        let edge = inset_shape(rect, radius, width / 2.0);
        unsafe {
            let color = self.solid(self.ink.film_edge);
            self.gpu
                .context
                .DrawRoundedRectangle(&edge, color, width, None);
        }
    }

    /// A length that is the same number of pixels everywhere.
    pub fn whole_pixels(&self, length: f32) -> f32 {
        self.on_pixels(&RectF::new(0.0, 0.0, length, length)).w
    }

    pub fn dot(&self, cx: f32, cy: f32, diameter: f32, color: ColorRgba) {
        let radius = diameter / 2.0;
        let bounds = RectF::new(cx - radius, cy - radius, diameter, diameter);
        self.mark(&bounds, radius, color);
    }

    /// The knob of a slider. It is white with a dark shadow in both inks.
    pub fn knob(&self, cx: f32, cy: f32, diameter: f32) {
        let circle = |spread: f32, drop: f32| {
            let side = diameter + 2.0 * spread;
            RectF::new(cx - side / 2.0, cy - side / 2.0 + drop, side, side)
        };
        for (spread, drop, color) in theme::KNOB {
            let circle = circle(spread, drop);
            self.fill(&circle, circle.w / 2.0, color);
        }
    }

    /// Width of a label in DIPs, at the scale of this canvas.
    pub fn label_width(&mut self, text: &str) -> f32 {
        self.text_width(text, TextStyle::Label)
    }

    /// Whether an icon is there, or known to be missing.
    pub fn has_icon(&self, key: &str) -> bool {
        self.bitmaps.contains(key) || self.missing.contains(key)
    }

    pub fn text_width(&mut self, text: &str, style: TextStyle) -> f32 {
        self.fonts.width(text, style, self.scale)
    }

    /// Draws only what is inside of `rect`, for something that scrolls.
    pub fn clipped(&mut self, rect: &RectF, draw: impl FnOnce(&mut Self)) {
        let edges = d2d_rect(rect);
        unsafe {
            let context = &self.gpu.context;
            context.PushAxisAlignedClip(&edges, D2D1_ANTIALIAS_MODE_ALIASED);
        }
        draw(self);
        unsafe { self.gpu.context.PopAxisAlignedClip() };
    }

    /// A line around a rectangle, on the inner side of its edge.
    pub fn outline(&self, rect: &RectF, radius: f32, width: f32, color: ColorRgba) {
        let shape = inset_shape(rect, radius, width / 2.0);
        unsafe {
            self.gpu
                .context
                .DrawRoundedRectangle(&shape, self.solid(color), width, None);
        }
    }

    /// The same line on the glass, above its shadow.
    pub fn case(&self, rect: &RectF, radius: f32, width: f32, color: ColorRgba) {
        let spread = theme::MARK_SHADOW_SPREAD;
        let shadow = RectF::new(rect.x, rect.y + spread / 2.0, rect.w, rect.h);
        let shadow = shadow.inset(-spread, -spread);
        let below = self.ink.shadow(theme::SYMBOL_SHADOW * color.a);
        self.outline(&shadow, radius + spread, width + 2.0 * spread, below);
        self.outline(rect, radius, width, color);
    }

    /// A close cross with round caps, above its shadow.
    pub fn cross(&self, rect: &RectF, stroke: f32, color: ColorRgba) {
        let spread = theme::MARK_SHADOW_SPREAD;
        let shadow = self.ink.shadow(theme::SYMBOL_SHADOW);
        for (drop, stroke, color) in [
            (spread / 2.0, stroke + 2.0 * spread, shadow),
            (0.0, stroke, color),
        ] {
            let corner = |x: f32, y: f32| Vector2 { X: x, Y: y + drop };
            let brush = self.solid(color);
            for (from, to) in [
                (corner(rect.x, rect.y), corner(rect.right(), rect.bottom())),
                (corner(rect.right(), rect.y), corner(rect.x, rect.bottom())),
            ] {
                unsafe {
                    self.gpu
                        .context
                        .DrawLine(from, to, brush, stroke, &self.gpu.round_stroke);
                }
            }
        }
    }

    /// A symbol on the glass, above its shadow, which fades with it.
    pub fn symbol(&self, symbol: Symbol, rect: &RectF, color: ColorRgba) {
        let shadow = self.ink.shadow(theme::SYMBOL_SHADOW * color.a);
        let shadow = Some(shadow).filter(|shadow| shadow.a > 0.0);
        self.draw_symbol(symbol, rect, color, shadow);
    }

    /// A symbol on something opaque, which needs no shadow.
    pub fn plain_symbol(&self, symbol: Symbol, rect: &RectF, color: ColorRgba) {
        self.draw_symbol(symbol, rect, color, None);
    }

    fn draw_symbol(
        &self,
        symbol: Symbol,
        rect: &RectF,
        color: ColorRgba,
        shadow: Option<ColorRgba>,
    ) {
        let glyph = match self.gpu.glyphs.get(symbol) {
            Ok(glyph) => glyph,
            Err(error) => {
                tracing::warn!(%error, ?symbol, "cannot create a symbol");
                return;
            }
        };
        let context = &self.gpu.context;
        // The grid is stretched to the rectangle, but the pen keeps its width.
        let unit = rect.w / GRID;
        let pen = theme::SYMBOL_STROKE * self.scale / unit;
        let spread = theme::MARK_SHADOW_SPREAD / unit;
        let place = |drop: f32| {
            let on_grid = Matrix3x2 {
                M11: unit,
                M12: 0.0,
                M21: 0.0,
                M22: unit,
                M31: rect.x,
                M32: rect.y + drop,
            };
            on_grid * self.place
        };
        let draw = |path: &ID2D1PathGeometry, width: f32, color: ColorRgba| unsafe {
            context.DrawGeometry(path, self.solid(color), width, &self.gpu.round_stroke);
        };
        let cast = |path: &ID2D1PathGeometry, strength: f32| {
            if let Some(shadow) = shadow {
                unsafe { context.SetTransform(&place(theme::MARK_SHADOW_SPREAD / 2.0)) };
                let faded = shadow.with_alpha(shadow.a * strength);
                draw(path, pen + 2.0 * spread, faded);
            }
            unsafe { context.SetTransform(&place(0.0)) };
        };
        if let Some(dim) = &glyph.dim {
            cast(dim, DIM);
            draw(dim, pen, color.with_alpha(color.a * DIM));
        }
        cast(&glyph.lit, 1.0);
        if let Some(line) = &glyph.line {
            draw(line, pen, color);
        }
        if let Some(fill) = &glyph.fill {
            unsafe { context.FillGeometry(fill, self.solid(color), None) };
            draw(fill, pen / 2.0, color); // rounds the corners
        }
        unsafe { context.SetTransform(&self.place) };
    }

    /// Takes away what was drawn where a symbol goes, and a margin around it. The glass
    /// shows there again.
    pub fn cut_out(&self, symbol: Symbol, rect: &RectF, margin: f32) {
        let Ok(glyph) = self.gpu.glyphs.get(symbol) else {
            return;
        };
        let context = &self.gpu.context;
        let unit = rect.w / GRID;
        let on_grid = Matrix3x2 {
            M11: unit,
            M12: 0.0,
            M21: 0.0,
            M22: unit,
            M31: rect.x,
            M32: rect.y,
        };
        let pen = (theme::SYMBOL_STROKE * self.scale + 2.0 * margin) / unit;
        self.take_away(|nothing| unsafe {
            context.SetTransform(&(on_grid * self.place));
            context.DrawGeometry(&glyph.lit, nothing, pen, &self.gpu.round_stroke);
            if let Some(fill) = &glyph.fill {
                context.FillGeometry(fill, nothing, None);
            }
            context.SetTransform(&self.place);
        });
    }

    /// The same for a rectangle.
    pub fn erase(&self, rect: &RectF, radius: f32) {
        let shape = inset_shape(rect, radius, 0.0);
        self.take_away(|nothing| unsafe {
            self.gpu.context.FillRoundedRectangle(&shape, nothing);
        });
    }

    /// What is drawn with this brush leaves nothing behind.
    fn take_away(&self, draw: impl FnOnce(&ID2D1SolidColorBrush)) {
        let context = &self.gpu.context;
        unsafe { context.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_COPY) };
        draw(self.solid(ColorRgba::hex(0x000000, 0.0)));
        unsafe { context.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER) };
    }

    /// One line of text above its shadow, which fades with it.
    pub fn text(
        &mut self,
        text: &str,
        rect: &RectF,
        style: TextStyle,
        align: TextAlign,
        color: ColorRgba,
    ) {
        let ink = self.ink;
        if ink.halo.a == 0.0 {
            return self.plain_text(text, rect, style, align, color);
        }
        let shadow = theme::TEXT_SHADOW.map(|(x, y, alpha)| (x, y, ink.shadow(alpha * color.a)));
        self.draw_text(text, rect, style, align, color, &shadow);
    }

    /// Text on something opaque, which needs no shadow.
    pub fn plain_text(
        &mut self,
        text: &str,
        rect: &RectF,
        style: TextStyle,
        align: TextAlign,
        color: ColorRgba,
    ) {
        self.draw_text(text, rect, style, align, color, &[]);
    }

    fn draw_text(
        &mut self,
        text: &str,
        rect: &RectF,
        style: TextStyle,
        align: TextAlign,
        color: ColorRgba,
        shadow: &[(f32, f32, ColorRgba)],
    ) {
        // The glyphs are laid out once and drawn several times.
        let size = (rect.w, rect.h);
        let Ok(layout) = self.fonts.layout(text, style, align, self.scale, size) else {
            return;
        };
        // Only emoji have colors of their own, and their shadow has none.
        let clip = D2D1_DRAW_TEXT_OPTIONS_CLIP;
        let colored = if style == TextStyle::Emoji || has_few_emoji(text) {
            clip | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT
        } else {
            clip
        };
        let shadow = shadow.iter().map(|(x, y, color)| (*x, *y, *color, clip));
        unsafe {
            let target: &ID2D1RenderTarget = &self.gpu.context;
            for (x, y, color, options) in shadow.chain([(0.0, 0.0, color, colored)]) {
                let origin = Vector2 {
                    X: rect.x + x,
                    Y: rect.y + y,
                };
                target.DrawTextLayout(origin, &layout, self.solid(color), options);
            }
        }
    }

    /// An app icon, or a neutral monogram for apps without one. An icon that is
    /// still loading leaves its place empty.
    pub fn icon(&mut self, key: &str, name: &str, rect: &RectF, opacity: f32) {
        if let Some(bitmap) = self.bitmaps.get(key) {
            unsafe {
                self.gpu.context.DrawBitmap(
                    bitmap,
                    Some(&d2d_rect(rect)),
                    opacity,
                    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                    None,
                    None,
                );
            }
        } else if self.missing.contains(key) {
            let inset = rect.w * 0.08;
            let tile = RectF::new(
                rect.x + inset,
                rect.y + inset,
                rect.w - 2.0 * inset,
                rect.h - 2.0 * inset,
            );
            let ink = |a: f32| self.ink.primary.with_alpha(a * opacity);
            let (film, letter) = (ink(0.12), ink(0.9));
            self.fill(&tile, rect.w * 0.2, film);
            let initial: String = name.chars().take(1).flat_map(char::to_uppercase).collect();
            let (style, align) = (TextStyle::Label, TextAlign::Center);
            self.text(&initial, &tile, style, align, letter);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn the_pictures_of_a_sheet_do_not_touch_each_other() {
        for side in [1, 33, 49, 65, 512, 900] {
            let room = Sheet::room(side);
            let whole = Sheet::WHOLE.max(side);
            assert!(room as u32 * side * side <= whole * whole);
            let last = Sheet::area(side, room - 1);
            assert!(last.right <= whole && last.bottom <= whole);
            if room > 1 {
                let (first, second) = (Sheet::area(side, 0), Sheet::area(side, 1));
                assert_eq!((first.right, first.top), (second.left, second.top));
                let below = Sheet::area(side, Sheet::columns(side) as usize);
                assert_eq!((below.left, below.top), (first.left, first.bottom));
            }
        }
        assert_eq!(Sheet::room(33), 225);
    }

    #[test]
    fn a_sheet_can_begin_with_some_pictures() {
        let side = 100;
        let pictures: Vec<_> = (1..=7).map(|color| vec![[color; 4]; 100 * 100]).collect();
        let pictures: Vec<_> = pictures.iter().map(Vec::as_slice).collect();
        let whole = Sheet::filled(side, &pictures);
        assert_eq!(whole.len(), 512 * 512);
        let color = |x: usize, y: usize| whole[y * 512 + x][0];
        // Five of them are in a line.
        assert_eq!([color(0, 0), color(99, 99), color(100, 0)], [1, 1, 2]);
        assert_eq!([color(499, 99), color(500, 99)], [5, 0]);
        assert_eq!([color(0, 100), color(199, 199), color(200, 199)], [6, 7, 0]);
        assert_eq!(color(0, 200), 0);
    }

    #[test]
    fn a_text_with_many_emoji_stays_without_colors() {
        assert!(!has_few_emoji(
            "Thank you! \u{65e5}\u{672c}\u{8a9e} \u{2192}"
        ));
        assert!(has_few_emoji("Coffee \u{2615}?"));
        assert!(has_few_emoji(&"\u{1f389}".repeat(8)));
        assert!(!has_few_emoji(&"\u{1f389}".repeat(9)));
    }

    #[test]
    fn the_cache_tracks_count_and_bytes() {
        let mut cache = BitmapCache::new(100);
        assert!(cache.is_empty());
        assert!(cache.insert("a", 1, 40));
        assert!(cache.insert("b", 2, 40));
        assert_eq!((cache.len(), cache.bytes()), (2, 80));
        assert_eq!(cache.get("a"), Some(&1));
        assert!(cache.insert("a", 3, 10), "replaces the superseded bitmap");
        assert_eq!((cache.len(), cache.bytes()), (2, 50));
        assert_eq!(cache.get("a"), Some(&3));
        assert_eq!(cache.get("missing"), None);
    }

    #[test]
    fn the_least_recently_used_entry_is_evicted_first() {
        let mut cache = BitmapCache::new(100);
        for key in ["a", "b", "c"] {
            cache.insert(key, (), 33);
        }
        cache.get("a");
        cache.insert("d", (), 33);
        assert!(!cache.contains("b"));
        assert!(cache.contains("a") && cache.contains("c") && cache.contains("d"));
        assert!(cache.bytes() <= 100);
    }

    #[test]
    fn oversized_bitmaps_are_refused_without_evicting() {
        let mut cache = BitmapCache::new(100);
        cache.insert("a", (), 60);
        assert!(!cache.insert("huge", (), 101));
        assert!(cache.contains("a") && !cache.contains("huge"));
    }

    #[test]
    fn removal_frees_the_budget() {
        let mut cache = BitmapCache::new(100);
        cache.insert("a", (), 60);
        assert!(cache.remove("a"));
        assert!(!cache.remove("a"));
        assert_eq!(cache.bytes(), 0);
        for key in ["a", "b", "c"] {
            cache.insert(key, (), 30);
        }
        cache.retain(|key| key == "b");
        assert_eq!((cache.len(), cache.bytes()), (1, 30));
        assert!(cache.contains("b"));
    }

    use crate::config::{TextColorMode, VisibilityMode};
    use crate::core::dock_state::{Process, RunningWindow};
    use crate::core::events::Surface;
    use crate::core::geometry::RectPx;
    use crate::core::power_state::Battery;
    use crate::dock_store::PinnedApp;
    use crate::platform::window::{EventQueue, OverlayWindow};
    use crate::platform::{live_test_lock, OleGuard};
    use crate::ui::dock_layout::{compute_dock_layout, DockFrame, IslandRoom};
    use crate::ui::theme::Layers;
    use windows::Win32::Graphics::Direct2D::{D2D1_BITMAP_OPTIONS_CPU_READ, D2D1_MAP_OPTIONS_READ};
    use windows::Win32::Graphics::Dxgi::{
        IDXGIAdapter3, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO,
    };

    /// Premultiplied BGRA pixels of the last painted frame.
    pub(crate) struct Frame(Vec<[u8; 4]>, u32);

    impl Frame {
        pub(crate) fn at(&self, x: f32, y: f32) -> [u8; 4] {
            self.0[y as usize * self.1 as usize + x as usize]
        }

        /// Where the pixels are that `wanted` accepts.
        pub(crate) fn places(&self, wanted: impl Fn(&[u8; 4]) -> bool) -> Vec<(i32, i32)> {
            let place = |index: usize| {
                let width = self.1 as i32;
                (index as i32 % width, index as i32 / width)
            };
            let pixels = self.0.iter().enumerate();
            let wanted = pixels.filter(|(_, pixel)| wanted(pixel));
            wanted.map(|(index, _)| place(index)).collect()
        }

        /// The smallest rectangle around all pixels that `wanted` accepts.
        fn extent(&self, wanted: impl Fn(&[u8; 4]) -> bool) -> RectPx {
            let pixels = self.0.iter().enumerate().filter(|(_, pixel)| wanted(pixel));
            pixels
                .map(|(index, _)| {
                    let (x, y) = (index as i32 % self.1 as i32, index as i32 / self.1 as i32);
                    RectPx::new(x, y, x + 1, y + 1)
                })
                .reduce(RectPx::union)
                .unwrap()
        }
    }

    impl Renderer {
        /// What this process has on the GPU, in bytes. The driver needs a moment to give back
        /// what is free, so this is the lowest of some looks.
        pub(crate) fn video_memory(&self) -> u64 {
            let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
            let looks = (0..20).map(|_| {
                std::thread::sleep(Duration::from_millis(4));
                unsafe {
                    let adapter = self.gpu.dxgi_device.GetAdapter().unwrap();
                    let adapter: IDXGIAdapter3 = adapter.cast().unwrap();
                    let segment = DXGI_MEMORY_SEGMENT_GROUP_LOCAL;
                    adapter.QueryVideoMemoryInfo(0, segment, &mut info).unwrap();
                }
                info.CurrentUsage
            });
            looks.min().unwrap()
        }

        /// Paints without presenting, so that the frame can be read back.
        fn draw(
            &mut self,
            surface: &GlassSurface,
            scale: f32,
            paint: impl FnOnce(&mut Canvas),
        ) -> Result<()> {
            let ink = self.style.ink(self.is_blurred(surface), self.dark);
            let swap = surface.swap.as_ref().unwrap();
            self.paint(&swap.target, surface.dpi, ink, scale, paint)
        }

        /// The pixels of something that is drawn with this ink.
        pub(crate) fn pixels(
            &mut self,
            surface: &GlassSurface,
            ink: Ink,
            paint: impl FnOnce(&mut Canvas),
        ) -> Frame {
            let swap = surface.swap.as_ref().unwrap();
            let target = &swap.target;
            self.paint(target, surface.dpi, ink, 1.0, paint).unwrap();
            self.read_back(surface)
        }

        fn read_back(&self, surface: &GlassSurface) -> Frame {
            let (width, height) = surface.size;
            let options = D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW;
            unsafe {
                let copy = self
                    .gpu
                    .context
                    .CreateBitmap(
                        D2D_SIZE_U { width, height },
                        None,
                        0,
                        &bitmap_properties(surface.dpi as f32, options),
                    )
                    .unwrap();
                let target = &surface.swap.as_ref().unwrap().target;
                copy.CopyFromBitmap(None, target, None).unwrap();
                let map = copy.Map(D2D1_MAP_OPTIONS_READ).unwrap();
                let mut pixels = Vec::new();
                for y in 0..height {
                    let row = map.bits.add((y * map.pitch) as usize).cast::<[u8; 4]>();
                    pixels.extend_from_slice(std::slice::from_raw_parts(row, width as usize));
                }
                copy.Unmap().unwrap();
                Frame(pixels, width)
            }
        }
    }

    fn pane(rect: RectF, tint: ColorRgba) -> Glass {
        Glass {
            rect,
            radius: 20.0,
            tint,
            rim: Rim::Dock,
        }
    }

    fn sample_state() -> DockState {
        let windows: Vec<_> = (1..=3)
            .map(|id| RunningWindow {
                id,
                app: PinnedApp {
                    id: format!("app{id}"),
                    display_name: format!("Application {id}"),
                    ..PinnedApp::default()
                },
                window_key: None,
                title: String::new(),
                minimized: false,
                process: Process::default(),
            })
            .collect();
        let mut state = DockState::new(VisibilityMode::AlwaysVisible);
        state.reconcile(&[], &windows, Some(1));
        state
    }

    #[test]
    fn the_dock_renders_when_idle_hovered_and_resized() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let queue = Rc::new(EventQueue::default());
        let window = OverlayWindow::new(Surface::Dock, queue).unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut surface = renderer.create_surface(window.hwnd()).unwrap();
        let red = IconImage {
            width: 64,
            height: 64,
            bgra: [0, 0, 255, 255].repeat(64 * 64),
        };
        renderer.upload_icon("app1", Some(&red)).unwrap();
        renderer.upload_icon("app2", None).unwrap();
        assert!(renderer.has_icon("app1") && renderer.has_icon("app2"));
        assert!(!renderer.has_icon("app3"));

        let room = IslandRoom {
            clock: 40.0,
            battery: Some(64.0),
        };
        let dock = DockFrame {
            scale: 1.0,
            ..DockFrame::of(&Config::default(), false, room)
        };
        let content = IslandContent {
            controls: [Symbol::Wifi(3), Symbol::Volume(2), Symbol::Sliders],
            power: Power {
                battery: Some(Battery {
                    percent: 84,
                    plugged_in: true,
                    is_charging: true,
                    seconds_left: None,
                }),
                is_saving: true,
            },
            shows_percent: true,
            clock: DockClock {
                time: "20:42".into(),
                date: Some("23 Dec".into()),
                ..DockClock::default()
            },
        };
        for (width, dpi) in [(1920, 96), (1280, 120), (2560, 144)] {
            let scale = dpi as f32 / 96.0;
            let (vw, vh) = (width as f32 / scale, dock.canvas_height());
            let height = (vh * scale).ceil() as u32;
            renderer
                .resize_surface(&mut surface, width, height, dpi)
                .unwrap();
            let mut state = sample_state();
            // Clear glass without any tint is as valid as the default.
            let hovered = [
                None,
                Some(DockTarget::App(0)),
                Some(DockTarget::Launcher),
                Some(DockTarget::Battery),
                Some(DockTarget::Clock),
            ];
            for (hovered, opacity) in hovered.into_iter().zip([0.0, 0.0, 0.06, 0.06, 0.06]) {
                renderer.set_style(GlassStyle {
                    tint: theme::GLASS_TINT_DARK.with_alpha(opacity),
                    ..*renderer.style()
                });
                state.set_hovered(hovered);
                let label = renderer.measure("Application 1", TextStyle::Label);
                assert!((40.0..160.0).contains(&label), "{label}");
                state.set_label_width(label);
                let layout = compute_dock_layout(&state, &dock, (vw, vh));
                renderer
                    .render_dock(&mut surface, &state, &layout, &content, false)
                    .unwrap();
                // Paint once more without presenting, to read the pixels.
                let icon = layout.icons[0];
                let pill = layout.pill;
                let glass = pane(pill, theme::GLASS_TINT_DARK);
                renderer
                    .draw(&surface, 1.0, |canvas| {
                        canvas.glass(&glass);
                        canvas.icon("app1", "", &icon, 1.0);
                    })
                    .unwrap();
                let frame = renderer.read_back(&surface);
                assert_eq!(frame.at(0.0, 0.0), [0; 4], "the canvas is transparent");
                let center = (icon.x + icon.w / 2.0) * scale;
                let middle = (icon.y + icon.h / 2.0) * scale;
                assert_eq!(frame.at(center, middle), [0, 0, 255, 255]);
                // Edge pixels are blended when the pill is between pixels.
                let row = |n: f32| {
                    let top = (pill.y * scale).ceil() + n * scale.round();
                    frame.at(pill.center_x() * scale, top)
                };
                let (dark, bright, inside) = (row(0.0), row(1.0), row(3.0));
                let black = |pixel: [u8; 4]| pixel[3] - pixel[0];
                assert!((25..60).contains(&black(dark)), "a soft edge: {dark:?}");
                assert!(
                    bright[0] > 80 && black(bright) < 20,
                    "bright rim: {bright:?}"
                );
                assert!(black(inside) < 5, "no gray inside: {inside:?}");
                assert!((5..50).contains(&inside[3]), "clear glass: {inside:?}");
                for pixel in [dark, bright, inside] {
                    assert!(pixel[0] == pixel[1] && pixel[1] == pixel[2], "{pixel:?}");
                }
            }
        }
        renderer.recover().unwrap();
        assert!(!renderer.has_icon("app1"), "bitmaps die with their device");
        surface.swap = None;
        renderer.resize_surface(&mut surface, 800, 127, 96).unwrap();
        let state = sample_state();
        let layout = compute_dock_layout(&state, &dock, (800.0, 127.0));
        renderer
            .render_dock(&mut surface, &state, &layout, &content, false)
            .unwrap();
        renderer.trim();
    }

    /// While music bends the glass, its upper edge is in another window. No line may be left
    /// where it was, and the round corners, the sides and the lower edge stay the same.
    #[test]
    fn only_the_straight_upper_edge_is_missing_in_open_glass() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let window = OverlayWindow::new(Surface::Dock, Rc::default()).unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut surface = renderer.create_surface(window.hwnd()).unwrap();
        for (dpi, width) in [
            (96, 220.0),
            (120, 220.0),
            (144, 90.0),
            (192, 220.0),
            (96, 36.0),
        ] {
            renderer
                .resize_surface(&mut surface, 480, 160, dpi)
                .unwrap();
            let scale = dpi as f32 / 96.0;
            let pill = RectF::new(9.0, 7.0, width, 55.0);
            let glass = Glass {
                radius: 17.6,
                ..pane(snap(&pill, scale), theme::GLASS_TINT_DARK)
            };
            let mut paint = |paint: &dyn Fn(&mut Canvas)| {
                renderer.pixels(&surface, Ink::LIGHT, |canvas| paint(canvas))
            };
            let whole = paint(&|canvas| canvas.glass(&glass));
            let open = paint(&|canvas| canvas.open_glass(&glass));
            let bare = paint(&|canvas| canvas.sheen(&glass.rect, glass.radius));
            let pixels = pill.to_px(scale);
            let (left, top) = (pixels.left as f32, pixels.top as f32);
            let place = RectF::new(left, top, pixels.width() as f32, pixels.height() as f32);
            let edge = straight_edge(&place, 17.6 * scale);
            let lines = top..top + 2.0 * scale.round();
            for (x, y) in (0..160).flat_map(|y| (0..480).map(move |x| (x as f32, y as f32))) {
                let (whole, open, bare) = (whole.at(x, y), open.at(x, y), bare.at(x, y));
                if edge.contains(&x) && lines.contains(&y) {
                    assert_eq!(open, bare, "a line at {x},{y} with {dpi} DPI");
                    assert_ne!(open, whole, "{x},{y}");
                } else {
                    assert_eq!(open, whole, "{x},{y} with {dpi} DPI");
                }
            }
        }
    }

    /// Two panes of glass above each other would blur twice.
    #[test]
    fn the_dock_has_no_glass_of_its_own_while_music_bends_it() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let window = OverlayWindow::new(Surface::Dock, Rc::default()).unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut surface = renderer.create_surface(window.hwnd()).unwrap();
        renderer.resize_surface(&mut surface, 800, 127, 96).unwrap();
        let mut state = sample_state();
        state.set_hovered(Some(DockTarget::App(0)));
        state.set_label_width(80.0);
        let dock = DockFrame::of(&Config::default(), false, IslandRoom::default());
        let layout = compute_dock_layout(&state, &dock, (800.0, 127.0));
        let content = IslandContent {
            controls: [Symbol::Wifi(3), Symbol::Volume(2), Symbol::Sliders],
            power: Power::default(),
            shows_percent: false,
            clock: DockClock::default(),
        };
        let pills = layout.pills().len();
        for (is_bent, panes) in [(false, pills), (true, 0), (false, pills)] {
            renderer
                .render_dock(&mut surface, &state, &layout, &content, is_bent)
                .unwrap();
            let shown = surface.panes.iter().filter(|pane| pane.placed.is_some());
            // The name of an app always has its own.
            let tooltip = usize::from(layout.tooltip.is_some());
            assert_eq!(shown.count(), panes + tooltip);
        }
    }

    /// The ring around an app that would open the files above it.
    #[test]
    fn the_ring_can_be_seen_on_every_glass_but_is_no_thick_outline() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let window = OverlayWindow::new(Surface::Dock, Rc::default()).unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut surface = renderer.create_surface(window.hwnd()).unwrap();
        for dpi in [96, 120, 144] {
            renderer
                .resize_surface(&mut surface, 200, 200, dpi)
                .unwrap();
            let scale = dpi as f32 / 96.0;
            let ring = RectF::new(20.0, 20.0, 50.0, 50.0);
            // How much light is left, from 0 to 1, where the glass has `below`.
            let mut light = |ink: Ink, below: f32, x: f32, y: f32| {
                let frame = renderer.pixels(&surface, ink, |canvas| canvas.ring(&ring));
                let [_, green, _, alpha] = frame.at(x * scale, y * scale).map(f32::from);
                green / 255.0 + below * (1.0 - alpha / 255.0)
            };
            let (middle, top, bottom) = (ring.center_x(), 21.0, 69.0);
            for (ink, below) in [(Ink::LIGHT, 0.1), (Ink::DARK, 0.93)] {
                let mut away = |x: f32, y: f32| (light(ink, below, x, y) - below).abs();
                let (upper, lower) = (away(middle, top), away(middle, bottom));
                assert!(upper > 0.35 && lower > 0.25, "{ink:?}: {upper} {lower}");
                assert!(upper > lower, "it catches the light at its top");
                assert!(away(middle, middle) < 0.2, "clear inside");
                assert_eq!(away(5.0, 5.0), 0.0);
            }
            let dark = light(Ink::DARK, 0.93, middle, top);
            assert!(dark > 0.3, "no black line on bright glass: {dark}");
        }
    }

    /// The window region is `to_px`. A pane that is one pixel wider would lose
    /// its rim on the right or at the bottom.
    #[test]
    fn snapped_rectangles_never_leave_their_region() {
        for dpi_scale in [1.0_f32, 1.25, 1.5, 1.75] {
            for step in 0..400 {
                let offset = step as f32 * 0.037;
                let rect = RectF::new(100.0 + offset, 7.3 + offset, 61.5 + offset * 1.7, 26.4);
                let region = rect.to_px(dpi_scale);
                let pane = snap(&rect, dpi_scale);
                let near = |a: f32, b: i32| (a * dpi_scale - b as f32).abs() < 0.01;
                assert!(near(pane.x, region.left) && near(pane.y, region.top));
                assert!(near(pane.right(), region.right) && near(pane.bottom(), region.bottom));
            }
        }
    }

    #[test]
    fn a_mismatched_pixel_buffer_is_refused() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        for (width, height, len) in [(64, 64, 100), (0, 0, 0), (u32::MAX, u32::MAX, 4)] {
            let bgra = vec![0; len];
            let image = IconImage {
                width,
                height,
                bgra,
            };
            assert!(renderer.upload_icon("bad", Some(&image)).is_err());
            assert!(!renderer.has_icon("bad"));
        }
    }

    /// What DWM is told to show for each pane: whether it is there, the tint
    /// alpha, and whether the blurred desktop is visible below it.
    fn shown(surface: &GlassSurface) -> Vec<(bool, u8, bool)> {
        let pane = |pane: &GlassPane| {
            let alpha = pane.tint_brush.Color().unwrap().A;
            let visible = pane.container.IsVisible().unwrap();
            (visible, alpha, pane.backdrop.IsVisible().unwrap())
        };
        surface.panes.iter().map(pane).collect()
    }

    const SMALL: RectF = RectF::new(0.0, 0.0, 100.0, 60.0);

    #[test]
    fn glass_is_clear_only_above_a_live_blur() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        renderer.transparency = true; // whatever this system is set to
        let window = OverlayWindow::new(Surface::Dock, Rc::default()).unwrap();
        let glass = |opacity| [pane(SMALL, theme::GLASS_TINT_DARK.with_alpha(opacity)); 2];
        let opaque = [(true, 245, false); 2]; // 0.96

        let mut surface = renderer.create_surface(window.hwnd()).unwrap();
        for dpi in [96, 120, 144] {
            renderer
                .resize_surface(&mut surface, 200, 100, dpi)
                .unwrap();
            for (opacity, alpha) in [(0.0, 0), (0.10, 26), (0.85, 217)] {
                renderer.place_glass(&mut surface, &glass(opacity)).unwrap();
                assert_eq!(shown(&surface), [(true, alpha, true); 2]);
            }
            for pane in &surface.panes {
                let brush = pane.backdrop.Brush().unwrap();
                let effect = brush.cast::<windows::UI::Composition::CompositionEffectBrush>();
                assert!(effect.is_ok(), "blurred, not only the bare backdrop");
            }
        }

        // `EnableTransparency = 0`, or a remote session.
        renderer.transparency = false;
        for opacity in [0.0, 0.10, 0.85] {
            renderer.place_glass(&mut surface, &glass(opacity)).unwrap();
            assert_eq!(shown(&surface), opaque);
        }

        // Windows cannot create the effect.
        drop(surface);
        renderer.transparency = true;
        renderer.frost = None;
        let mut surface = renderer.create_surface(window.hwnd()).unwrap();
        renderer.resize_surface(&mut surface, 200, 100, 96).unwrap();
        for opacity in [0.0, 0.10, 0.85] {
            renderer.place_glass(&mut surface, &glass(opacity)).unwrap();
            assert_eq!(shown(&surface), opaque);
        }
    }

    #[test]
    fn a_surface_has_as_many_panes_as_were_ever_needed() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let renderer = Renderer::new().unwrap();
        let window = OverlayWindow::new(Surface::Dock, Rc::default()).unwrap();
        let mut surface = renderer.create_surface(window.hwnd()).unwrap();
        renderer.resize_surface(&mut surface, 200, 100, 96).unwrap();
        let mut visible = |count: usize| {
            let glass = vec![pane(SMALL, theme::GLASS_TINT_DARK); count];
            renderer.place_glass(&mut surface, &glass).unwrap();
            // The foreground stays above every pane.
            let layers = surface.root.Children().unwrap();
            assert_eq!(layers.Count().unwrap(), surface.panes.len() as i32 + 1);
            let top = layers.into_iter().last().unwrap();
            assert_eq!(top, surface.foreground.cast().unwrap());
            let shown = shown(&surface);
            (shown.len(), shown.iter().filter(|pane| pane.0).count())
        };
        assert_eq!(visible(1), (1, 1));
        assert_eq!(visible(9), (9, 9));
        assert_eq!(visible(2), (9, 2), "the others are hidden, not leaked");
        assert_eq!(visible(3), (9, 3));
        assert_eq!(visible(0), (9, 0));
    }

    /// The settings show their sample of glass above a picture.
    #[test]
    fn a_picture_lies_between_the_first_pane_and_the_others() {
        use std::sync::atomic::{AtomicU32, Ordering};
        static PAINTED: AtomicU32 = AtomicU32::new(0);
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let window = OverlayWindow::new(Surface::Settings, Rc::default()).unwrap();
        let mut surface = renderer.create_surface(window.hwnd()).unwrap();
        renderer
            .resize_surface(&mut surface, 300, 200, 144)
            .unwrap();
        let picture = |width: f32| Picture {
            rect: RectF::new(20.0, 10.0, width, 40.0),
            radius: 8.0,
            paint: |canvas, (width, height)| {
                PAINTED.fetch_add(1, Ordering::Relaxed);
                let all = RectF::new(0.0, 0.0, width, height);
                canvas.fill(&all, 0.0, ColorRgba::hex(0xFF0000, 1.0));
            },
        };
        let glass = [pane(SMALL, theme::GLASS_TINT_DARK); 3];
        let mut show = |picture: Option<Picture>| {
            let dialog = Dialog {
                glass: &glass,
                picture,
                ink: Ink::DARK,
            };
            let mut ink = None;
            let paint = |canvas: &mut Canvas| ink = Some(canvas.ink());
            renderer
                .render_dialog(&mut surface, &dialog, paint)
                .unwrap();
            assert_eq!(ink, Some(Ink::DARK));
            let layers: Vec<_> = surface.root.Children().unwrap().into_iter().collect();
            let place = |visual: &windows::UI::Composition::Visual| {
                layers.iter().position(|layer| layer == visual).unwrap()
            };
            let panes = surface.panes.iter();
            let panes: Vec<_> = panes
                .map(|pane| place(&pane.container.cast().unwrap()))
                .collect();
            let picture = surface.picture.as_ref();
            let picture = picture.map(|picture| place(&picture.visual.cast().unwrap()));
            (panes, picture, PAINTED.load(Ordering::Relaxed))
        };
        assert_eq!(show(None), (vec![0, 1, 2], None, 0));
        assert_eq!(show(Some(picture(60.0))), (vec![0, 2, 3], Some(1), 1));
        // It is painted once, and not in every frame.
        assert_eq!(show(Some(picture(60.0))), (vec![0, 2, 3], Some(1), 1));
        assert_eq!(show(Some(picture(80.0))), (vec![0, 2, 3], Some(1), 2));
        assert_eq!(show(None), (vec![0, 1, 2], None, 2));
    }

    /// The settings are full of text, so what lies behind them has to dissolve. Their
    /// sample of glass has the blur of the dock.
    #[test]
    fn only_the_first_pane_of_a_dialog_is_frosted_more() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let window = OverlayWindow::new(Surface::Settings, Rc::default()).unwrap();
        let mut surface = renderer.create_dialog_surface(window.hwnd()).unwrap();
        renderer
            .resize_surface(&mut surface, 300, 200, 144)
            .unwrap();
        let dialog = Dialog {
            glass: &[pane(SMALL, theme::GLASS_TINT_DARK); 3],
            picture: None,
            ink: Ink::DARK,
        };
        let shown = renderer.render_dialog(&mut surface, &dialog, |_| ());
        shown.unwrap();
        let brush = |index: usize| surface.panes[index].backdrop.Brush().unwrap();
        assert_ne!(brush(0), brush(1));
        assert_eq!(brush(1), brush(2));
        assert_eq!(surface.blur, theme::BACKDROP_BLUR * 1.5);
        const { assert!(theme::DIALOG_BLUR > 3.0 * theme::BACKDROP_BLUR) };
    }

    /// Blur, tint and ink follow the settings on the same window and swap chain.
    #[test]
    fn a_new_style_reaches_a_surface_that_exists() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        renderer.transparency = true;
        let window = OverlayWindow::new(Surface::Dock, Rc::default()).unwrap();
        let mut surface = renderer.create_surface(window.hwnd()).unwrap();
        renderer
            .resize_surface(&mut surface, 100, 100, 144)
            .unwrap();
        let chain = surface.swap.as_ref().unwrap().chain.clone();
        for (rgb, opacity, blur, ink) in [
            (theme::GLASS_TINT_RGB, 0.10, 3.5, Ink::LIGHT),
            (0xF4F6FA, 0.40, 8.0, Ink::DARK),
            (0x203040, 0.40, 2.0, Ink::LIGHT),
        ] {
            let style = GlassStyle {
                tint: ColorRgba::hex(rgb, opacity),
                blur,
                ink: TextColorMode::Auto,
                adapts: false,
            };
            renderer.set_style(style);
            let mut seen = None;
            renderer
                .render(&mut surface, &[pane(SMALL, style.tint)], 1.0, |canvas| {
                    seen = Some(canvas.ink());
                })
                .unwrap();
            assert_eq!(seen, Some(ink));
            assert_eq!(surface.blur, blur * 1.5, "in pixels at 150 %");
            let color = surface.panes[0].tint_brush.Color().unwrap();
            let shown = [color.R, color.G, color.B, color.A].map(u32::from);
            let alpha = (opacity * 255.0).round() as u32;
            assert_eq!(shown, [rgb >> 16, rgb >> 8 & 0xFF, rgb & 0xFF, alpha]);
        }
        assert_eq!(surface.swap.as_ref().unwrap().chain, chain);
        assert_eq!(surface.panes.len(), 1);
    }

    /// Where the background is as bright as the ink, only this outline separates
    /// the two.
    #[test]
    fn marks_have_a_closed_outline_in_both_inks_at_every_dpi() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let window = OverlayWindow::new(Surface::Dock, Rc::default()).unwrap();
        let mut surface = renderer.create_surface(window.hwnd()).unwrap();
        for (mode, ink) in [
            (TextColorMode::Light, Ink::LIGHT),
            (TextColorMode::Dark, Ink::DARK),
        ] {
            renderer.set_style(GlassStyle {
                ink: mode,
                ..*renderer.style()
            });
            for dpi in [96, 120, 144] {
                let scale = dpi as f32 / 96.0;
                let pixels = (64.0 * scale) as u32;
                renderer
                    .resize_surface(&mut surface, pixels, pixels, dpi)
                    .unwrap();
                let area = RectF::new(10.0, 16.0, 44.0, 28.0);
                let small = RectF::new(20.0, 20.0, 22.0, 22.0);
                let cross = RectF::new(20.0, 20.0, 7.0, 7.0);
                let bar = RectF::new(30.0, 10.0, 2.0, 38.0);
                let (style, align) = (TextStyle::Label, TextAlign::Center);
                let marks: [&dyn Fn(&mut Canvas); 5] = [
                    &|canvas| canvas.text("Hx", &area, style, align, ink.primary),
                    &|canvas| canvas.symbol(Symbol::Bluetooth, &small, ink.primary),
                    &|canvas| canvas.cross(&cross, 1.5, ink.primary),
                    &|canvas| canvas.dot(30.0, 30.0, theme::DOT_SIZE_ACTIVE, ink.dot_active),
                    &|canvas| canvas.mark(&bar, 1.0, ink.primary),
                ];
                for (index, draw) in marks.iter().enumerate() {
                    renderer.draw(&surface, 1.0, |canvas| draw(canvas)).unwrap();
                    let frame = renderer.read_back(&surface);
                    // Premultiplied: ink and outline are at opposite ends.
                    let is_ink = |pixel: &[u8; 4]| match mode {
                        TextColorMode::Dark => pixel[3] > 150 && pixel[0] < pixel[3] / 2,
                        _ => pixel[0] > 120,
                    };
                    let body = frame.extent(is_ink);
                    let all = frame.extent(|pixel| pixel[3] > 3);
                    let widest = (1.25 * scale).ceil() as i32 + 1;
                    for margin in [
                        body.left - all.left,
                        body.top - all.top,
                        all.right - body.right,
                        all.bottom - body.bottom,
                    ] {
                        let fits = (1..=widest).contains(&margin);
                        assert!(fits, "{mode:?} {index} at {dpi}: {body:?} in {all:?}");
                    }
                }
            }
        }
    }

    /// Layers and rims have crisp lines of one pixel, which catch light at the top.
    #[test]
    fn the_edges_of_layers_are_crisp() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let window = OverlayWindow::new(Surface::Settings, Rc::default()).unwrap();
        let mut surface = renderer.create_surface(window.hwnd()).unwrap();
        for dpi in [96, 120, 144] {
            let scale = dpi as f32 / 96.0;
            let line = scale.round();
            renderer
                .resize_surface(&mut surface, 200, 160, dpi)
                .unwrap();
            // Not on whole pixels at 125 %.
            let area = RectF::new(9.0, 11.0, 81.0, 53.0);
            let px = area.rounded(scale);
            let (left, top) = (px.x * scale, px.y * scale);
            let (x, y) = (px.center_x() * scale, px.center_y() * scale);
            let round = |v: f32| (v + 0.5).floor();
            let (left, top) = (round(left), round(top));
            for ink in [Ink::LIGHT, Ink::DARK] {
                let layers = Layers::of(&ink);
                for layer in [layers.sidebar, layers.card, layers.plate, layers.well] {
                    let paint = |canvas: &mut Canvas| canvas.layer(&area, 12.0, &layer);
                    let frame = renderer.pixels(&surface, ink, paint);
                    let near = |pixel: [u8; 4], films: &[ColorRgba]| {
                        // What the films add to black, and how much they cover.
                        let light = films.iter().fold(0.0, |v, c| v * (1.0 - c.a) + c.r * c.a);
                        let clear: f32 = films.iter().map(|c| 1.0 - c.a).product();
                        let off = |byte: u8, share: f32| (f32::from(byte) - share * 255.0).abs();
                        off(pixel[1], light) < 2.0 && off(pixel[3], 1.0 - clear) < 2.0
                    };
                    let outside = [frame.at(left - 1.0, y), frame.at(x, top - 1.0)];
                    assert_eq!(outside, [[0; 4]; 2], "{layer:?} at {dpi}");
                    let side = frame.at(left, y);
                    assert!(near(side, &[layer.fill, layer.line]), "{side:?} {layer:?}");
                    let inside = frame.at(left + 2.0 * line, y);
                    assert!(near(inside, &[layer.fill]), "{inside:?} {layer:?}");
                    // The light is on the line, or inside of a dark one.
                    let is_dark = layer.line.r == 0.0;
                    let row = if is_dark { line } else { 0.0 };
                    let (lit, flank) = (frame.at(x, top + row), frame.at(left + row, y));
                    let glow = i32::from(lit[1]) - i32::from(flank[1]);
                    if layer.gleam == 0.0 {
                        assert_eq!(glow, 0, "{layer:?}");
                    } else {
                        assert!(glow > 20, "{glow}: {layer:?} at {dpi}");
                    }
                }
                let rim =
                    |canvas: &mut Canvas| canvas.rim(&area.rounded(scale), 12.0, Rim::Control);
                let frame = renderer.pixels(&surface, ink, rim);
                let (outer, inner) = (frame.at(x, top), frame.at(x, top + line));
                assert!(outer[0] == 0 && outer[3] > 30, "{outer:?}");
                assert!(inner[0] > 100 && inner[0] == inner[3], "{inner:?}");
                let middle = frame.at(left + line, y);
                assert!((40..90).contains(&middle[0]), "{middle:?}");
                assert_eq!(frame.at(x, y), [0; 4], "only an edge");
            }
        }
    }

    /// Each symbol fills its box and nothing beyond it, and no two look alike.
    #[test]
    fn every_symbol_is_drawn_inside_its_box() {
        use crate::ui::icons_vec::tests::ALL;
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let window = OverlayWindow::new(Surface::Dock, Rc::default()).unwrap();
        let mut surface = renderer.create_surface(window.hwnd()).unwrap();
        for dpi in [96, 144] {
            let scale = dpi as f32 / 96.0;
            let pixels = (40.0 * scale) as u32;
            renderer
                .resize_surface(&mut surface, pixels, pixels, dpi)
                .unwrap();
            let area = RectF::new(8.0, 8.0, 24.0, 24.0);
            let mut frames: Vec<(Symbol, Vec<[u8; 4]>)> = Vec::new();
            for symbol in ALL {
                let color = theme::TEXT_PRIMARY;
                renderer
                    .draw(&surface, 1.0, |canvas| canvas.symbol(symbol, &area, color))
                    .unwrap();
                let frame = renderer.read_back(&surface);
                let drawn = frame.extent(|pixel| pixel[3] > 8);
                let area = area.to_px(scale);
                assert!(area.covers(&drawn), "{symbol:?}: {drawn:?} in {area:?}");
                let longest = drawn.width().max(drawn.height());
                assert!(longest * 2 > area.width(), "{symbol:?} is tiny: {drawn:?}");
                let twin = frames.iter().find(|(_, other)| *other == frame.0);
                let expected = (symbol == Symbol::Volume(9)).then_some(Symbol::Volume(3));
                assert_eq!(twin.map(|(symbol, _)| *symbol), expected, "{symbol:?}");
                frames.push((symbol, frame.0));
            }
        }
    }

    /// A number that changes must not push its neighbors around.
    #[test]
    fn digits_are_equally_wide_and_long_text_is_cut_off() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let widths: Vec<f32> = ["111%", "888%", "407%"]
            .into_iter()
            .map(|text| renderer.measure(text, TextStyle::Label))
            .collect();
        assert!(widths.iter().all(|w| *w == widths[0]), "{widths:?}");
        let fonts = &mut renderer.fonts;
        let (style, align) = (TextStyle::Caption, TextAlign::Trailing);
        let name = "A network with quite a long name";
        let layout = fonts.layout(name, style, align, 1.0, (60.0, 20.0)).unwrap();
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut metrics).unwrap() };
        assert!(metrics.width <= 60.0 && metrics.lineCount == 1);
        for scale in 0..40 {
            let scale = 1.0 + scale as f32 / 100.0;
            fonts.format(style, align, scale).unwrap();
            assert!(fonts.formats.len() <= 24, "old scales are forgotten");
        }
    }

    #[test]
    fn icons_keep_their_size_and_stay_inside_their_region() {
        for step in 0..100 {
            let rect = RectF::new(10.0 + step as f32 * 0.07, 5.0, 44.0, 44.0);
            let (px, icon) = (rect.to_px(1.0), rect.rounded(1.0));
            assert_eq!((icon.w, icon.h), (44.0, 44.0));
            assert!(icon.x >= px.left as f32 && icon.right() <= px.right as f32);
        }
    }

    #[test]
    fn device_loss_is_recognized() {
        for code in [DXGI_ERROR_DEVICE_REMOVED, D2DERR_RECREATE_TARGET] {
            assert!(is_device_lost(&code.into()));
        }
        assert!(!is_device_lost(&E_UNEXPECTED.into()));
    }
}
