//! Glass surfaces: a live backdrop blur below Direct2D foreground content.
//!
//! `dwm.exe` samples and blurs the desktop behind each glass pane, so an idle
//! dock over a playing video costs this process nothing. The foreground swap
//! chain is presented only when something changed.

use std::collections::HashSet;
use std::rc::Rc;

use windows::core::{w, Interface, Result, BOOL, HSTRING};
use windows::System::DispatcherQueueController;
use windows::Win32::Foundation::{
    D2DERR_RECREATE_TARGET, DXGI_STATUS_OCCLUDED, E_INVALIDARG, E_UNEXPECTED, HMODULE, HWND,
};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT, D2D_RECT_F,
    D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1, ID2D1LinearGradientBrush,
    ID2D1RenderTarget, ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
    D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
    D2D1_CAP_STYLE_ROUND, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2,
    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_LINE_JOIN_ROUND, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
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
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_METRICS, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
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
    CompositionBrush, CompositionColorBrush, CompositionRoundedRectangleGeometry, Compositor,
    ContainerVisual, SpriteVisual,
};
use windows_numerics::{Vector2, Vector3};

use crate::core::dock_state::DockState;
use crate::core::geometry::RectF;
use crate::platform::icons::IconImage;
use crate::platform::window::EventQueue;
use crate::ui::dock_layout::DockLayoutSnapshot;
use crate::ui::glass_effect::backdrop_brush;
use crate::ui::shadow::PaneShadow;
use crate::ui::theme::{self, ColorRgba};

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
    rim: ID2D1LinearGradientBrush,
    sheen: ID2D1LinearGradientBrush,
    round_stroke: ID2D1StrokeStyle,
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
            let rim = Self::vertical_gradient(&context, theme::GLASS_RIM)?;
            let sheen = Self::vertical_gradient(&context, theme::GLASS_SHEEN)?;
            let d2d_factory: &windows::Win32::Graphics::Direct2D::ID2D1Factory = &factory;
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
                rim,
                sheen,
                round_stroke,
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

/// One rounded rectangle of blurred and tinted desktop.
struct GlassPane {
    container: ContainerVisual,
    geometry: CompositionRoundedRectangleGeometry,
    backdrop: SpriteVisual,
    /// Whether `backdrop` has a brush that shows the blurred desktop.
    backdrop_available: bool,
    tint: SpriteVisual,
    tint_brush: CompositionColorBrush,
}

impl GlassPane {
    /// The pane is opaque until `set_backdrop` succeeds.
    fn new(compositor: &Compositor) -> Result<Self> {
        let container = compositor.CreateContainerVisual()?;
        let geometry = compositor.CreateRoundedRectangleGeometry()?;
        container.SetClip(&compositor.CreateGeometricClipWithGeometry(&geometry)?)?;

        let backdrop = compositor.CreateSpriteVisual()?;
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
            backdrop_available: false,
            tint,
            tint_brush,
        })
    }

    fn set_backdrop(&mut self, brush: Option<&CompositionBrush>) {
        self.backdrop_available = brush.is_some_and(|brush| self.backdrop.SetBrush(brush).is_ok());
    }

    /// Places the pane, in client pixels. Without `transparency`, or without a
    /// backdrop, the pane is opaque.
    fn place(&self, rect: &RectF, radius: f32, tint: ColorRgba, transparency: bool) -> Result<()> {
        let blurred = transparency && self.backdrop_available;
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
        let byte = |value: f32| (value * 255.0).round() as u8;
        self.tint_brush.SetColor(Color {
            A: byte(tint.a),
            R: byte(tint.r),
            G: byte(tint.g),
            B: byte(tint.b),
        })?;
        self.container.SetIsVisible(true)
    }
}

/// Fields drop in order: the target refers to a buffer of the chain.
struct SwapChain {
    target: ID2D1Bitmap1,
    chain: IDXGISwapChain1,
}

/// The visual tree of one overlay window: glass panes below, content above.
pub struct GlassSurface {
    swap: Option<SwapChain>,
    size: (u32, u32),
    /// 0 until the first `resize_surface`.
    dpi: u32,
    foreground: SpriteVisual,
    panes: Vec<GlassPane>,
    root: ContainerVisual,
    _target: DesktopWindowTarget,
}

impl GlassSurface {
    pub fn set_opacity(&self, opacity: f32) {
        let _ = self.root.SetOpacity(opacity);
    }

    /// Detaches the content while the window is hidden, so that DWM has no
    /// backdrop to blur.
    pub fn set_shown(&self, shown: bool) {
        let _ = self.root.SetIsVisible(shown);
    }

    /// Drops the swap chain, which belongs to a lost device.
    pub fn invalidate(&mut self) {
        self.swap = None;
    }

    fn dpi_scale(&self) -> f32 {
        self.dpi as f32 / 96.0
    }
}

/// A glass pane to show, in DIPs.
#[derive(Debug, Clone, Copy)]
pub struct Glass {
    pub rect: RectF,
    pub radius: f32,
    pub tint: ColorRgba,
}

struct TextFormats {
    scale: f32,
    centered: IDWriteTextFormat,
    leading: IDWriteTextFormat,
}

/// Owns the GPU device, the icon bitmaps and the composition thread context.
pub struct Renderer {
    bitmaps: BitmapCache<ID2D1Bitmap1>,
    missing: HashSet<String>,
    text: Option<TextFormats>,
    font_family: HSTRING,
    dwrite: IDWriteFactory,
    gpu: Gpu,
    transparency: bool,
    compositor: Compositor,
    /// Composition commits from this queue. It must outlive the compositor.
    _queue: DispatcherQueueController,
}

impl Renderer {
    /// Requires COM on this thread, which must pump messages.
    pub fn new() -> Result<Self> {
        // SAFETY: the options are fully initialized.
        let (queue, dwrite) = unsafe {
            let queue = CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_NONE,
            })?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            (queue, dwrite)
        };
        let compositor = Compositor::new()?;
        Ok(Self {
            bitmaps: BitmapCache::new(BITMAP_BUDGET_BYTES),
            missing: HashSet::new(),
            text: None,
            font_family: pick_font(&dwrite),
            dwrite,
            gpu: Gpu::new()?,
            transparency: transparency_enabled(),
            compositor,
            _queue: queue,
        })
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
        unsafe { self.gpu.dxgi_device.Trim() };
    }

    pub fn create_surface(&self, window: HWND, panes: usize) -> Result<GlassSurface> {
        let target = create_window_target(&self.compositor, window)?;
        let root = self.compositor.CreateContainerVisual()?;
        target.SetRoot(&root)?;
        let panes = (0..panes)
            .map(|_| GlassPane::new(&self.compositor))
            .collect::<Result<Vec<_>>>()?;
        for pane in &panes {
            root.Children()?.InsertAtTop(&pane.container)?;
        }
        let foreground = self.compositor.CreateSpriteVisual()?;
        root.Children()?.InsertAtTop(&foreground)?;
        Ok(GlassSurface {
            swap: None,
            size: (0, 0),
            dpi: 0,
            foreground,
            panes,
            root,
            _target: target,
        })
    }

    /// A shadow for one glass pane, in its own click-through window.
    pub fn create_shadow(&self, queue: Rc<EventQueue>) -> Result<PaneShadow> {
        PaneShadow::new(&self.compositor, queue)
    }

    /// Gives the surface a swap chain of the given pixel size, and its panes a
    /// backdrop blur that suits the DPI.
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
        if surface.dpi != dpi {
            let brush = backdrop_brush(&self.compositor, dpi as f32 / 96.0)
                .map_err(|error| tracing::warn!(%error, "no live backdrop, glass is opaque"))
                .ok();
            for pane in &mut surface.panes {
                pane.set_backdrop(brush.as_ref());
            }
        }
        surface.swap = None;
        let (width, height) = (width.max(1), height.max(1));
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
        surface.foreground.SetBrush(&brush)?;
        surface.foreground.SetSize(Vector2 {
            X: width as f32,
            Y: height as f32,
        })?;
        surface.swap = Some(SwapChain { target, chain });
        surface.size = (width, height);
        surface.dpi = dpi;
        Ok(())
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

    pub fn clear_icons(&mut self) {
        self.bitmaps.clear();
        self.missing.clear();
    }

    /// Width of a label at scale 1, in DIPs.
    pub fn measure_label(&mut self, text: &str) -> f32 {
        let text: Vec<u16> = text.encode_utf16().collect();
        let mut metrics = DWRITE_TEXT_METRICS::default();
        let measured = self.create_format(1.0, DWRITE_TEXT_ALIGNMENT_LEADING);
        // SAFETY: valid text slice and out pointer.
        let measured = measured.and_then(|format| unsafe {
            self.dwrite
                .CreateTextLayout(&text, &format, 4096.0, 64.0)?
                .GetMetrics(&mut metrics)
        });
        match measured {
            Ok(()) => metrics.widthIncludingTrailingWhitespace.ceil() + 1.0,
            Err(_) => text.len() as f32 * theme::FONT_SIZE_LABEL * 0.6,
        }
    }

    fn create_format(&self, scale: f32, align: DWRITE_TEXT_ALIGNMENT) -> Result<IDWriteTextFormat> {
        // SAFETY: the family name is a static string.
        unsafe {
            let format = self.dwrite.CreateTextFormat(
                &self.font_family,
                None,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                theme::FONT_SIZE_LABEL * scale,
                w!(""),
            )?;
            format.SetTextAlignment(align)?;
            format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            let ellipsis = self.dwrite.CreateEllipsisTrimmingSign(&format)?;
            format.SetTrimming(
                &DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    ..Default::default()
                },
                &ellipsis,
            )?;
            Ok(format)
        }
    }

    fn ensure_text(&mut self, scale: f32) -> Result<()> {
        if self.text.as_ref().is_none_or(|text| text.scale != scale) {
            self.text = Some(TextFormats {
                scale,
                centered: self.create_format(scale, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                leading: self.create_format(scale, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            });
        }
        Ok(())
    }

    /// Shows `glass` and presents what `paint` draws above it. `scale` is the
    /// UI scale, which only affects the text size.
    pub fn render(
        &mut self,
        surface: &GlassSurface,
        glass: &[Option<Glass>],
        scale: f32,
        paint: impl FnOnce(&mut Canvas),
    ) -> Result<()> {
        self.place_glass(surface, glass)?;
        self.paint(surface, scale, paint)?;
        let swap = surface.swap.as_ref().ok_or(E_UNEXPECTED)?;
        // SAFETY: drawing has ended and the target is released.
        let status = unsafe { swap.chain.Present(1, DXGI_PRESENT(0)) };
        if status == DXGI_STATUS_OCCLUDED {
            return Ok(());
        }
        status.ok()
    }

    fn place_glass(&self, surface: &GlassSurface, glass: &[Option<Glass>]) -> Result<()> {
        let dpi = surface.dpi_scale();
        for (index, pane) in surface.panes.iter().enumerate() {
            match glass.get(index).copied().flatten() {
                Some(Glass { rect, radius, tint }) => {
                    let px = RectF::new(rect.x * dpi, rect.y * dpi, rect.w * dpi, rect.h * dpi);
                    pane.place(&px, radius * dpi, tint, self.transparency)?;
                }
                None => pane.container.SetIsVisible(false)?,
            }
        }
        Ok(())
    }

    fn paint(
        &mut self,
        surface: &GlassSurface,
        scale: f32,
        paint: impl FnOnce(&mut Canvas),
    ) -> Result<()> {
        self.ensure_text(scale)?;
        let swap = surface.swap.as_ref().ok_or(E_UNEXPECTED)?;
        let text = self.text.as_ref().ok_or(E_UNEXPECTED)?;
        let context = self.gpu.context.clone();
        // SAFETY: draw calls are enclosed by `BeginDraw` and `EndDraw`, and the
        // target belongs to the same device.
        unsafe {
            context.SetTarget(&swap.target);
            context.SetDpi(surface.dpi as f32, surface.dpi as f32);
            context.BeginDraw();
            context.Clear(Some(&D2D1_COLOR_F::default()));
            paint(&mut Canvas {
                gpu: &self.gpu,
                bitmaps: &mut self.bitmaps,
                missing: &self.missing,
                dwrite: &self.dwrite,
                text,
                dpi_scale: surface.dpi_scale(),
            });
            let ended = context.EndDraw(None, None);
            context.SetTarget(None);
            ended
        }
    }

    pub fn render_dock(
        &mut self,
        surface: &GlassSurface,
        state: &DockState,
        layout: &DockLayoutSnapshot,
        glass_opacity: f32,
    ) -> Result<()> {
        let dpi = surface.dpi_scale();
        // Resting edges sit on whole pixels. Moving ones stay exact, because
        // rounding every frame would make them shiver.
        let settled = !state.needs_animation_tick();
        let place = |rect: &RectF| if settled { snap(rect, dpi) } else { *rect };
        let place_icon = |rect: &RectF| {
            if settled {
                round_edges(rect, dpi)
            } else {
                *rect
            }
        };
        let s = layout.scale;
        let pill = Glass {
            rect: place(&layout.pill),
            radius: theme::DOCK_CORNER_RADIUS * s,
            tint: theme::GLASS_TINT_DARK.with_alpha(glass_opacity),
        };
        let tooltip = layout.tooltip.as_ref().map(|rect| Glass {
            rect: place(rect),
            radius: theme::TOOLTIP_RADIUS * s,
            tint: theme::GLASS_TINT_ELEVATED.with_alpha(theme::tooltip_opacity(glass_opacity)),
        });
        self.render(surface, &[Some(pill), tooltip], s, |canvas| {
            canvas.glass(&pill.rect, pill.radius);
            if let Some(separator) = &layout.separator {
                canvas.separator(separator);
            }
            for (index, item) in state.items().iter().enumerate() {
                let being_dragged = layout.drag_icon.is_some_and(|(i, _)| i == index);
                let opacity = if being_dragged { 0.3 } else { 1.0 };
                canvas.icon(
                    &item.key,
                    &item.name,
                    &place_icon(&layout.icons[index]),
                    opacity,
                );
                if let Some(dot) = layout.dots[index] {
                    let color = if dot.focused {
                        theme::DOT_ACTIVE
                    } else {
                        theme::DOT_RUNNING
                    };
                    canvas.dot(dot.cx, dot.cy, dot.diameter, color);
                }
            }
            if let Some(indicator) = &layout.drop_indicator {
                canvas.mark(indicator, indicator.w / 2.0, theme::TEXT_PRIMARY);
            }
            if let Some((index, rect)) = &layout.drag_icon {
                let item = &state.items()[*index];
                canvas.icon(&item.key, &item.name, rect, 0.95);
            }
            if let (Some(glass), Some(index)) = (&tooltip, state.tooltip_index()) {
                canvas.glass(&glass.rect, glass.radius);
                let inset = theme::TOOLTIP_PAD_X * s * 0.5;
                let text = RectF::new(
                    glass.rect.x + inset,
                    glass.rect.y,
                    glass.rect.w - 2.0 * inset,
                    glass.rect.h,
                );
                let name = &state.items()[index].name;
                canvas.text(name, &text, TextAlign::Center, theme::TEXT_PRIMARY);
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

/// Moves a rectangle to the nearest whole pixels, which keeps an icon at its
/// natural size. The result stays within `RectF::to_px`.
fn round_edges(rect: &RectF, dpi_scale: f32) -> RectF {
    let round = |v: f32| (v * dpi_scale).round() / dpi_scale;
    let (x, y) = (round(rect.x), round(rect.y));
    RectF::new(x, y, round(rect.right()) - x, round(rect.bottom()) - y)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAlign {
    Center,
    Leading,
}

/// Drawing primitives in DIPs. Valid only inside `Renderer::render`.
pub struct Canvas<'a> {
    gpu: &'a Gpu,
    bitmaps: &'a mut BitmapCache<ID2D1Bitmap1>,
    missing: &'a HashSet<String>,
    dwrite: &'a IDWriteFactory,
    text: &'a TextFormats,
    dpi_scale: f32,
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

    /// The optics of a glass pane: sheen and edge.
    pub fn glass(&self, rect: &RectF, radius: f32) {
        let shape = inset_shape(rect, radius, 0.0);
        let (gpu, context) = (self.gpu, &self.gpu.context);
        unsafe {
            stretch(&gpu.sheen, rect);
            context.FillRoundedRectangle(&shape, &gpu.sheen);
        }
        self.rim(rect, radius);
    }

    /// The glass edge: a dark outer hairline, and inside it one that catches
    /// light at the top and, more weakly, at the bottom.
    pub fn rim(&self, rect: &RectF, radius: f32) {
        let width = self.hairline_width();
        let outer = inset_shape(rect, radius, width * 0.5);
        let inner = inset_shape(rect, radius, width * 1.5);
        let (gpu, context) = (self.gpu, &self.gpu.context);
        unsafe {
            let dark = self.solid(theme::GLASS_EDGE_DARK);
            context.DrawRoundedRectangle(&outer, dark, width, None);
            stretch(&gpu.rim, rect);
            context.DrawRoundedRectangle(&inner, &gpu.rim, width, None);
        }
    }

    /// A vertical divider on whole pixels, engraved into the glass.
    pub fn separator(&self, rect: &RectF) {
        let width = self.hairline_width();
        let line = round_edges(rect, self.dpi_scale);
        for (side, color) in [-width, 0.0].into_iter().zip(theme::GLASS_SEPARATOR) {
            let line = RectF::new(line.x + side, line.y, width, line.h);
            unsafe {
                self.gpu
                    .context
                    .FillRectangle(&d2d_rect(&line), self.solid(color));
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

    /// A small light mark on a dark one that is slightly larger.
    pub fn mark(&self, rect: &RectF, radius: f32, color: ColorRgba) {
        let spread = theme::MARK_SHADOW_SPREAD;
        let shadow = RectF::new(
            rect.x - spread,
            rect.y - spread,
            rect.w + 2.0 * spread,
            rect.h + 2.0 * spread,
        );
        self.fill(&shadow, radius + spread, theme::MARK_SHADOW);
        self.fill(rect, radius, color);
    }

    pub fn dot(&self, cx: f32, cy: f32, diameter: f32, color: ColorRgba) {
        let radius = diameter / 2.0;
        let bounds = RectF::new(cx - radius, cy - radius, diameter, diameter);
        self.mark(&bounds, radius, color);
    }

    /// A close cross with round caps, above its shadow.
    pub fn cross(&self, rect: &RectF, stroke: f32, color: ColorRgba) {
        let spread = theme::MARK_SHADOW_SPREAD;
        for (drop, stroke, color) in [
            (spread / 2.0, stroke + 2.0 * spread, theme::CROSS_SHADOW),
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

    /// One line of light text above its shadow, which fades with it.
    pub fn text(&self, text: &str, rect: &RectF, align: TextAlign, color: ColorRgba) {
        let text: Vec<u16> = text.encode_utf16().collect();
        let format = match align {
            TextAlign::Center => &self.text.centered,
            TextAlign::Leading => &self.text.leading,
        };
        let black = |alpha: f32| ColorRgba::hex(0x000000, alpha * color.a);
        let shadow = theme::TEXT_SHADOW.map(|(x, y, alpha)| (x, y, black(alpha)));
        unsafe {
            // The glyphs are laid out once and drawn several times.
            let layout = self.dwrite.CreateTextLayout(&text, format, rect.w, rect.h);
            let Ok(layout) = layout else { return };
            let target: &ID2D1RenderTarget = &self.gpu.context;
            for (x, y, color) in shadow.into_iter().chain([(0.0, 0.0, color)]) {
                let origin = Vector2 {
                    X: rect.x + x,
                    Y: rect.y + y,
                };
                let brush = self.solid(color);
                target.DrawTextLayout(origin, &layout, brush, D2D1_DRAW_TEXT_OPTIONS_CLIP);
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
            let faded = |color: ColorRgba, a: f32| color.with_alpha(a * opacity);
            self.fill(&tile, rect.w * 0.2, faded(theme::TEXT_PRIMARY, 0.12));
            let initial: String = name.chars().take(1).flat_map(char::to_uppercase).collect();
            let color = faded(theme::TEXT_PRIMARY, 0.9);
            self.text(&initial, &tile, TextAlign::Center, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    }

    use crate::config::VisibilityMode;
    use crate::core::dock_state::RunningWindow;
    use crate::core::events::Surface;
    use crate::core::geometry::RectPx;
    use crate::platform::window::{EventQueue, OverlayWindow};
    use crate::platform::{live_test_lock, OleGuard};
    use crate::ui::dock_layout::{canvas_height, compute_dock_layout};
    use windows::Win32::Graphics::Direct2D::{D2D1_BITMAP_OPTIONS_CPU_READ, D2D1_MAP_OPTIONS_READ};

    /// Premultiplied BGRA pixels of the last painted frame.
    struct Frame(Vec<[u8; 4]>, u32);

    impl Frame {
        fn at(&self, x: f32, y: f32) -> [u8; 4] {
            self.0[y as usize * self.1 as usize + x as usize]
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

    fn sample_state() -> DockState {
        let windows: Vec<_> = (1..=3)
            .map(|id| RunningWindow {
                id,
                app_key: format!("app{id}"),
                window_key: None,
                exe_path: String::new(),
                aumid: None,
                app_name: format!("Application {id}"),
                title: String::new(),
                minimized: false,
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
        let mut surface = renderer.create_surface(window.hwnd(), 2).unwrap();
        let red = IconImage {
            width: 64,
            height: 64,
            bgra: [0, 0, 255, 255].repeat(64 * 64),
        };
        renderer.upload_icon("app1", Some(&red)).unwrap();
        renderer.upload_icon("app2", None).unwrap();
        assert!(renderer.has_icon("app1") && renderer.has_icon("app2"));
        assert!(!renderer.has_icon("app3"));

        for (width, dpi) in [(1920, 96), (1280, 120), (2560, 144)] {
            let scale = dpi as f32 / 96.0;
            let (vw, vh) = (width as f32 / scale, canvas_height(1.0));
            let height = (vh * scale).ceil() as u32;
            renderer
                .resize_surface(&mut surface, width, height, dpi)
                .unwrap();
            let mut state = sample_state();
            // Clear glass without any tint is as valid as the default.
            for (hovered, opacity) in [(None, 0.0), (Some(0), 0.0), (Some(0), 0.10)] {
                state.set_hovered(hovered);
                let label = renderer.measure_label("Application 1");
                assert!((40.0..160.0).contains(&label), "{label}");
                state.set_label_width(label);
                let layout = compute_dock_layout(&state, vw, vh, 1.0);
                renderer
                    .render_dock(&surface, &state, &layout, opacity)
                    .unwrap();
                // Paint once more without presenting, to read the pixels.
                let icon = layout.icons[0];
                let pill = layout.pill;
                renderer
                    .paint(&surface, 1.0, |canvas| {
                        canvas.glass(&pill, 20.0);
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
                assert!(dark[3] > 60 && dark[0] < 60, "dark edge: {dark:?}");
                assert!(bright[0] > 70, "bright rim: {bright:?}");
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
        let layout = compute_dock_layout(&state, 800.0, 127.0, 1.0);
        renderer
            .render_dock(&surface, &state, &layout, 0.10)
            .unwrap();
        renderer.trim();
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

    /// What DWM is told to show for each pane: the tint alpha, and whether the
    /// blurred desktop is visible below it.
    fn shown(surface: &GlassSurface) -> Vec<(u8, bool)> {
        let pane = |pane: &GlassPane| {
            let alpha = pane.tint_brush.Color().unwrap().A;
            (alpha, pane.backdrop.IsVisible().unwrap())
        };
        surface.panes.iter().map(pane).collect()
    }

    #[test]
    fn glass_is_clear_only_above_a_live_blur() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        renderer.transparency = true; // whatever this system is set to
        let window = OverlayWindow::new(Surface::Dock, Rc::default()).unwrap();
        let mut surface = renderer.create_surface(window.hwnd(), 2).unwrap();
        let glass = |opacity| {
            [Some(Glass {
                rect: RectF::new(0.0, 0.0, 100.0, 60.0),
                radius: 20.0,
                tint: theme::GLASS_TINT_DARK.with_alpha(opacity),
            }); 2]
        };
        let opaque = [(245, false); 2]; // 0.96

        // No backdrop yet, as when the effect cannot be created.
        for opacity in [0.0, 0.10, 0.85] {
            renderer.place_glass(&surface, &glass(opacity)).unwrap();
            assert_eq!(shown(&surface), opaque);
        }

        for dpi in [96, 120, 144] {
            renderer
                .resize_surface(&mut surface, 200, 100, dpi)
                .unwrap();
            for pane in &surface.panes {
                let brush = pane.backdrop.Brush().unwrap();
                let effect = brush.cast::<windows::UI::Composition::CompositionEffectBrush>();
                assert!(effect.is_ok(), "blurred, not only the bare backdrop");
            }
            for (opacity, alpha) in [(0.0, 0), (0.10, 26), (0.85, 217)] {
                renderer.place_glass(&surface, &glass(opacity)).unwrap();
                assert_eq!(shown(&surface), [(alpha, true); 2]);
            }
        }

        // `EnableTransparency = 0`, or a remote session.
        renderer.transparency = false;
        for opacity in [0.0, 0.10, 0.85] {
            renderer.place_glass(&surface, &glass(opacity)).unwrap();
            assert_eq!(shown(&surface), opaque);
        }
    }

    /// On a white window, only this outline separates light marks from the glass.
    #[test]
    fn light_marks_have_a_closed_dark_outline_at_every_dpi() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let window = OverlayWindow::new(Surface::Dock, Rc::default()).unwrap();
        let mut surface = renderer.create_surface(window.hwnd(), 1).unwrap();
        for dpi in [96, 120, 144] {
            let scale = dpi as f32 / 96.0;
            let pixels = (64.0 * scale) as u32;
            renderer
                .resize_surface(&mut surface, pixels, pixels, dpi)
                .unwrap();
            let area = RectF::new(10.0, 16.0, 44.0, 28.0);
            let cross = RectF::new(20.0, 20.0, 7.0, 7.0);
            let light = theme::TEXT_PRIMARY;
            let marks: [&dyn Fn(&Canvas); 4] = [
                &|canvas| canvas.text("Hx", &area, TextAlign::Center, light),
                &|canvas| canvas.cross(&cross, 1.5, light),
                &|canvas| canvas.dot(30.0, 30.0, theme::DOT_SIZE_ACTIVE, theme::DOT_ACTIVE),
                &|canvas| canvas.mark(&RectF::new(30.0, 10.0, 2.0, 38.0), 1.0, light),
            ];
            for (index, draw) in marks.iter().enumerate() {
                renderer
                    .paint(&surface, 1.0, |canvas| draw(canvas))
                    .unwrap();
                let frame = renderer.read_back(&surface);
                let body = frame.extent(|pixel| pixel[0] > 120);
                let all = frame.extent(|pixel| pixel[3] > 8);
                let widest = (1.25 * scale).ceil() as i32 + 1;
                for margin in [
                    body.left - all.left,
                    body.top - all.top,
                    all.right - body.right,
                    all.bottom - body.bottom,
                ] {
                    let fits = (1..=widest).contains(&margin);
                    assert!(fits, "mark {index} at {dpi} dpi: {body:?} in {all:?}");
                }
            }
        }
    }

    #[test]
    fn icons_keep_their_size_and_stay_inside_their_region() {
        for step in 0..100 {
            let rect = RectF::new(10.0 + step as f32 * 0.07, 5.0, 44.0, 44.0);
            let (px, icon) = (rect.to_px(1.0), round_edges(&rect, 1.0));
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
