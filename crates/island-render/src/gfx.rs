//! Direct2D / DirectWrite drawing into composition surfaces.
//!
//! Drawing happens only when content changes. Everything is drawn in
//! device-independent pixels; the surface itself is sized in physical pixels
//! so text is sharp at any scale.

use std::cell::{Cell, RefCell};

use windows::core::{Error, Interface, Result, HSTRING, PCWSTR};
use windows::Foundation::Size;
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{HMODULE, POINT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED,
    D2D1_FIGURE_END_OPEN, D2D_RECT_F, D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::D2D1_BITMAP_PROPERTIES1;
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1, ID2D1SolidColorBrush,
    D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_SMALL, D2D1_CAP_STYLE_ROUND,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ELLIPSE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
    D2D1_LINE_JOIN_ROUND, D2D1_QUADRATIC_BEZIER_SEGMENT, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES1, D2D1_SWEEP_DIRECTION_CLOCKWISE,
    D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextLayout, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapPaletteTypeMedianCut, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::WinRT::Composition::{
    ICompositionDrawingSurfaceInterop, ICompositionGraphicsDeviceInterop, ICompositorInterop,
};
use windows::UI::Composition::{CompositionDrawingSurface, CompositionGraphicsDevice, Compositor};
use windows_numerics::{Matrix3x2, Vector2};

use crate::theme::Rgba;

#[derive(Clone, Copy, Debug)]
pub struct TextStyle {
    pub size: f32,
    /// 400 regular, 600 semibold.
    pub weight: i32,
    /// Fixed-width digits.
    pub tabular: bool,
}

/// Which kind of device ended up being used. Reported in diagnostics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    Hardware,
    /// Software rasteriser: the fallback when the GPU driver refuses.
    Warp,
}

pub struct Gfx {
    d2d_factory: ID2D1Factory1,
    dwrite: IDWriteFactory,
    // Held only to keep the device alive; replaced after device loss.
    d2d_device: RefCell<ID2D1Device>,
    comp_device: CompositionGraphicsDevice,
    kind: Cell<DeviceKind>,
    font_family: HSTRING,
}

fn create_d2d_device(factory: &ID2D1Factory1) -> Result<(ID2D1Device, DeviceKind)> {
    let mut last = Error::empty();
    // The bar's drawings are small and are redrawn only when something
    // changes; the compositor (DWM) does all the motion on the GPU whichever
    // device drew them. So the software device (WARP) is the default:
    // measured on this PC against the default hardware device (an NVIDIA
    // laptop GPU) it saves 40 MB of private memory and about 230 ms of
    // start-up, loads no vendor driver into the process and does not wake
    // the discrete GPU. `CREST_GFX=hardware` puts the hardware device first.
    // <https://learn.microsoft.com/windows/win32/direct3darticles/directx-warp>
    let hardware_first = std::env::var("CREST_GFX").is_ok_and(|v| v == "hardware");
    let mut order = [
        (D3D_DRIVER_TYPE_WARP, DeviceKind::Warp),
        (D3D_DRIVER_TYPE_HARDWARE, DeviceKind::Hardware),
    ];
    if hardware_first {
        order.reverse();
    }
    for (driver, kind) in order {
        match create_for_driver(factory, driver) {
            Ok(device) => return Ok((device, kind)),
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn create_d3d(driver: D3D_DRIVER_TYPE) -> Result<ID3D11Device> {
    let mut d3d: Option<ID3D11Device> = None;
    // SAFETY: out pointer is a valid Option; other arguments are plain values.
    unsafe {
        D3D11CreateDevice(
            None,
            driver,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut d3d),
            None,
            None,
        )?;
    }
    d3d.ok_or_else(Error::empty)
}

fn create_for_driver(factory: &ID2D1Factory1, driver: D3D_DRIVER_TYPE) -> Result<ID2D1Device> {
    let dxgi: IDXGIDevice = create_d3d(driver)?.cast()?;
    // SAFETY: dxgi is a valid device created above.
    unsafe { factory.CreateDevice(&dxgi) }
}

pub fn is_device_lost(e: &Error) -> bool {
    e.code() == DXGI_ERROR_DEVICE_REMOVED || e.code() == DXGI_ERROR_DEVICE_RESET
}

impl Gfx {
    pub fn new(compositor: &Compositor, font_family: &str) -> Result<Self> {
        // SAFETY: standard factory creation; no pointers besides the out value.
        let d2d_factory: ID2D1Factory1 =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let (d2d_device, kind) = create_d2d_device(&d2d_factory)?;
        let interop: ICompositorInterop = compositor.cast()?;
        // SAFETY: d2d_device is valid; the compositor takes its own reference.
        let comp_device = unsafe { interop.CreateGraphicsDevice(&d2d_device)? };
        Ok(Self {
            d2d_factory,
            dwrite,
            d2d_device: RefCell::new(d2d_device),
            comp_device,
            kind: Cell::new(kind),
            font_family: font_family.into(),
        })
    }

    pub fn kind(&self) -> DeviceKind {
        self.kind.get()
    }

    /// Call `f` (on a compositor thread) whenever the rendering device behind
    /// the drawing surfaces has been replaced and their pixels must be redrawn.
    pub fn on_device_replaced(&self, f: impl Fn() + Send + Sync + 'static) -> Result<()> {
        use windows::Foundation::TypedEventHandler;
        self.comp_device
            .RenderingDeviceReplaced(&TypedEventHandler::new(move |_, _| {
                f();
                Ok(())
            }))?;
        Ok(())
    }

    /// Replace a lost graphics device. Existing surfaces stay valid but lose
    /// their pixels, so the caller must redraw everything afterwards.
    pub fn recreate_device(&self) -> Result<()> {
        let (device, kind) = create_d2d_device(&self.d2d_factory)?;
        let interop: ICompositionGraphicsDeviceInterop = self.comp_device.cast()?;
        // SAFETY: device is valid; the composition device takes a reference.
        unsafe { interop.SetRenderingDevice(&device)? };
        self.d2d_device.replace(device);
        self.kind.set(kind);
        Ok(())
    }

    pub fn create_surface(
        &self,
        width_px: i32,
        height_px: i32,
    ) -> Result<CompositionDrawingSurface> {
        self.comp_device.CreateDrawingSurface(
            Size {
                Width: width_px.max(1) as f32,
                Height: height_px.max(1) as f32,
            },
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied,
        )
    }

    pub fn resize_surface(
        &self,
        surface: &CompositionDrawingSurface,
        width_px: i32,
        height_px: i32,
    ) -> Result<()> {
        surface.Resize(SizeInt32 {
            Width: width_px.max(1),
            Height: height_px.max(1),
        })
    }

    /// Clear the surface and draw into it. `scale` is physical pixels per DIP.
    pub fn draw(
        &self,
        surface: &CompositionDrawingSurface,
        scale: f32,
        paint: &dyn Fn(&Painter) -> Result<()>,
    ) -> Result<()> {
        let interop: ICompositionDrawingSurfaceInterop = surface.cast()?;
        let mut offset = POINT::default();
        // SAFETY: offset is a valid out pointer. BeginDraw/EndDraw are paired
        // on every path below.
        let ctx: ID2D1DeviceContext = unsafe { interop.BeginDraw(None, &mut offset)? };
        let result = (|| unsafe {
            // The surface may live inside a shared atlas: draw at the offset.
            ctx.SetTransform(&Matrix3x2 {
                m11: scale,
                m12: 0.0,
                m21: 0.0,
                m22: scale,
                m31: offset.x as f32,
                m32: offset.y as f32,
            });
            ctx.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
            let brush = ctx.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 1.0,
                },
                None,
            )?;
            paint(&Painter {
                ctx: &ctx,
                brush,
                gfx: self,
            })
        })();
        // SAFETY: paired with BeginDraw above.
        let end = unsafe { interop.EndDraw() };
        result.and(end)
    }

    /// Lay out a single line of text. With a finite `max_width` the text is
    /// trimmed with an ellipsis rather than wrapped or squeezed.
    pub fn layout(
        &self,
        text: &str,
        style: TextStyle,
        max_width: f32,
    ) -> Result<IDWriteTextLayout> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: all strings are valid for the duration of each call.
        unsafe {
            let format = self.dwrite.CreateTextFormat(
                &self.font_family,
                None,
                DWRITE_FONT_WEIGHT(style.weight),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                style.size,
                PCWSTR(windows::core::w!("").as_ptr()),
            )?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            if max_width.is_finite() {
                let sign = self.dwrite.CreateEllipsisTrimmingSign(&format)?;
                let trimming = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                format.SetTrimming(&trimming, &sign)?;
            }
            let width = if max_width.is_finite() {
                max_width
            } else {
                4096.0
            };
            let layout = self.dwrite.CreateTextLayout(&wide, &format, width, 256.0)?;
            if style.tabular {
                let typography = self.dwrite.CreateTypography()?;
                typography.AddFontFeature(DWRITE_FONT_FEATURE {
                    nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                    parameter: 1,
                })?;
                layout.SetTypography(
                    &typography,
                    DWRITE_TEXT_RANGE {
                        startPosition: 0,
                        length: wide.len() as u32,
                    },
                )?;
            }
            Ok(layout)
        }
    }

    /// Lay out one glyph of the system icon font at `size` DIPs.
    /// <https://learn.microsoft.com/windows/apps/design/style/segoe-fluent-icons-font>
    fn icon_layout(&self, glyph: char, size: f32) -> Result<IDWriteTextLayout> {
        let mut buf = [0u16; 2];
        let wide = glyph.encode_utf16(&mut buf);
        // SAFETY: all strings are valid for the duration of each call.
        unsafe {
            let format = self.dwrite.CreateTextFormat(
                windows::core::w!("Segoe Fluent Icons"),
                None,
                DWRITE_FONT_WEIGHT(400),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                PCWSTR(windows::core::w!("").as_ptr()),
            )?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            self.dwrite.CreateTextLayout(wide, &format, 256.0, 256.0)
        }
    }

    /// Width and height of a single line of text, in DIPs.
    pub fn measure(&self, text: &str, style: TextStyle, max_width: f32) -> Result<(f32, f32)> {
        let layout = self.layout(text, style, max_width)?;
        let mut m = DWRITE_TEXT_METRICS::default();
        // SAFETY: m is a valid out pointer.
        unsafe { layout.GetMetrics(&mut m)? };
        Ok((m.widthIncludingTrailingWhitespace.min(max_width), m.height))
    }
}

/// Drawing commands, in DIPs relative to the surface's top-left corner.
/// One step of a path, in DIPs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seg {
    /// Start a new figure here.
    Move(f32, f32),
    Line(f32, f32),
    /// Quadratic curve: control point, end point.
    Quad(f32, f32, f32, f32),
    /// The shorter circular arc of this radius to a point; clockwise or not.
    Arc(f32, f32, f32, bool),
    /// Join the figure back to its start.
    Close,
}

pub struct Painter<'a> {
    ctx: &'a ID2D1DeviceContext,
    brush: ID2D1SolidColorBrush,
    gfx: &'a Gfx,
}

impl Painter<'_> {
    fn set(&self, c: Rgba) {
        // SAFETY: brush is a valid COM object owned by self.
        unsafe {
            self.brush.SetColor(&D2D1_COLOR_F {
                r: c.r,
                g: c.g,
                b: c.b,
                a: c.a,
            })
        };
    }

    pub fn fill_round_rect(&self, x: f32, y: f32, w: f32, h: f32, r: f32, c: Rgba) {
        self.set(c);
        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: x,
                top: y,
                right: x + w,
                bottom: y + h,
            },
            radiusX: r,
            radiusY: r,
        };
        // SAFETY: valid context between BeginDraw and EndDraw.
        unsafe { self.ctx.FillRoundedRectangle(&rr, &self.brush) };
    }

    // A drawing primitive: position, size, radius, stroke and colour are all needed.
    #[allow(clippy::too_many_arguments)]
    pub fn stroke_round_rect(&self, x: f32, y: f32, w: f32, h: f32, r: f32, width: f32, c: Rgba) {
        self.set(c);
        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: x,
                top: y,
                right: x + w,
                bottom: y + h,
            },
            radiusX: r,
            radiusY: r,
        };
        // SAFETY: valid context between BeginDraw and EndDraw.
        unsafe { self.ctx.DrawRoundedRectangle(&rr, &self.brush, width, None) };
    }

    pub fn fill_circle(&self, cx: f32, cy: f32, r: f32, c: Rgba) {
        self.set(c);
        let e = D2D1_ELLIPSE {
            point: Vector2 { x: cx, y: cy },
            radiusX: r,
            radiusY: r,
        };
        // SAFETY: valid context between BeginDraw and EndDraw.
        unsafe { self.ctx.FillEllipse(&e, &self.brush) };
    }

    pub fn stroke_circle(&self, cx: f32, cy: f32, r: f32, width: f32, c: Rgba) {
        self.set(c);
        let e = D2D1_ELLIPSE {
            point: Vector2 { x: cx, y: cy },
            radiusX: r,
            radiusY: r,
        };
        // SAFETY: valid context between BeginDraw and EndDraw.
        unsafe { self.ctx.DrawEllipse(&e, &self.brush, width, None) };
    }

    pub fn fill_polygon(&self, points: &[(f32, f32)], c: Rgba) -> Result<()> {
        let Some((first, rest)) = points.split_first() else {
            return Ok(());
        };
        self.set(c);
        // SAFETY: the sink is opened, written and closed in order.
        unsafe {
            let path = self.gfx.d2d_factory.CreatePathGeometry()?;
            let sink = path.Open()?;
            sink.BeginFigure(
                Vector2 {
                    x: first.0,
                    y: first.1,
                },
                D2D1_FIGURE_BEGIN_FILLED,
            );
            for p in rest {
                sink.AddLine(Vector2 { x: p.0, y: p.1 });
            }
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            self.ctx.FillGeometry(&path, &self.brush, None);
        }
        Ok(())
    }

    /// Draw an encoded image (PNG, JPEG...) into a square. `false` if it
    /// cannot be decoded, so the caller can draw something else.
    /// <https://learn.microsoft.com/windows/win32/direct2d/how-to-load-a-direct2d-bitmap-from-a-file>
    pub fn image(&self, bytes: &[u8], x: f32, y: f32, side: f32) -> bool {
        let draw = || -> Result<()> {
            // SAFETY: plain COM calls; `bytes` outlives the stream, which is
            // released at the end of this closure.
            unsafe {
                let wic: IWICImagingFactory =
                    CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
                let stream = wic.CreateStream()?;
                stream.InitializeFromMemory(bytes)?;
                let decoder = wic.CreateDecoderFromStream(
                    &stream,
                    std::ptr::null(),
                    WICDecodeMetadataCacheOnDemand,
                )?;
                let frame = decoder.GetFrame(0)?;
                let converted = wic.CreateFormatConverter()?;
                converted.Initialize(
                    &frame,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeMedianCut,
                )?;
                let bitmap = self.ctx.CreateBitmapFromWicBitmap(&converted, None)?;
                self.ctx.DrawBitmap(
                    &bitmap,
                    Some(&D2D_RECT_F {
                        left: x,
                        top: y,
                        right: x + side,
                        bottom: y + side,
                    }),
                    1.0,
                    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                    None,
                    None,
                );
            }
            Ok(())
        };
        draw().is_ok()
    }

    /// Draw top-down BGRA pixels (premultiplied alpha) into a square.
    pub fn pixels(&self, width: u32, height: u32, bgra: &[u8], x: f32, y: f32, side: f32) -> bool {
        if width == 0 || height == 0 || bgra.len() != (width * height * 4) as usize {
            return false;
        }
        let properties = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        // SAFETY: `bgra` holds exactly height rows of width * 4 bytes.
        unsafe {
            let Ok(bitmap) = self.ctx.CreateBitmap(
                D2D_SIZE_U { width, height },
                Some(bgra.as_ptr().cast()),
                width * 4,
                &properties,
            ) else {
                return false;
            };
            self.ctx.DrawBitmap(
                &bitmap,
                Some(&D2D_RECT_F {
                    left: x,
                    top: y,
                    right: x + side,
                    bottom: y + side,
                }),
                1.0,
                D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                None,
                None,
            );
        }
        true
    }

    /// Draw top-down BGRA pixels (premultiplied alpha) into a square with
    /// rounded corners: the picture is the brush of a rounded rectangle.
    /// <https://learn.microsoft.com/windows/win32/api/d2d1_1/nf-d2d1_1-id2d1devicecontext-createbitmapbrush(id2d1bitmap_constd2d1_bitmap_brush_properties1_constd2d1_brush_properties_id2d1bitmapbrush1)>
    // A drawing primitive: the picture, its place, size and corner are all needed.
    #[allow(clippy::too_many_arguments)]
    pub fn pixels_round(
        &self,
        width: u32,
        height: u32,
        bgra: &[u8],
        x: f32,
        y: f32,
        side: f32,
        radius: f32,
    ) -> bool {
        if width == 0 || height == 0 || bgra.len() != (width * height * 4) as usize {
            return false;
        }
        let properties = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        // SAFETY: `bgra` holds exactly height rows of width * 4 bytes; the
        // bitmap and brush are released at the end of this block.
        unsafe {
            let Ok(bitmap) = self.ctx.CreateBitmap(
                D2D_SIZE_U { width, height },
                Some(bgra.as_ptr().cast()),
                width * 4,
                &properties,
            ) else {
                return false;
            };
            let Ok(brush) = self.ctx.CreateBitmapBrush(&bitmap, None, None) else {
                return false;
            };
            // The brush lies in the drawing's own coordinates: scale the
            // picture to the square and move it there.
            brush.SetTransform(&Matrix3x2 {
                m11: side / width as f32,
                m12: 0.0,
                m21: 0.0,
                m22: side / height as f32,
                m31: x,
                m32: y,
            });
            brush.SetInterpolationMode1(D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC);
            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: x,
                    top: y,
                    right: x + side,
                    bottom: y + side,
                },
                radiusX: radius,
                radiusY: radius,
            };
            self.ctx.FillRoundedRectangle(&rr, &brush);
        }
        true
    }

    /// Stroke a path with round caps and joins; with `fill`, fill it too.
    /// <https://learn.microsoft.com/windows/win32/direct2d/path-geometries-overview>
    pub fn path(&self, segs: &[Seg], fill: bool, width: f32, c: Rgba) -> Result<()> {
        self.set(c);
        let v = |x: f32, y: f32| Vector2 { x, y };
        // SAFETY: the sink is opened, written and closed in order; every
        // figure that is begun is ended before the next begins or the close.
        unsafe {
            let path = self.gfx.d2d_factory.CreatePathGeometry()?;
            let sink = path.Open()?;
            let begin = if fill {
                D2D1_FIGURE_BEGIN_FILLED
            } else {
                D2D1_FIGURE_BEGIN_HOLLOW
            };
            let mut open = false;
            for seg in segs {
                match *seg {
                    Seg::Move(x, y) => {
                        if open {
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);
                        }
                        sink.BeginFigure(v(x, y), begin);
                        open = true;
                    }
                    Seg::Line(x, y) if open => sink.AddLine(v(x, y)),
                    Seg::Quad(cx, cy, x, y) if open => {
                        sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                            point1: v(cx, cy),
                            point2: v(x, y),
                        });
                    }
                    Seg::Arc(r, x, y, clockwise) if open => sink.AddArc(&D2D1_ARC_SEGMENT {
                        point: v(x, y),
                        size: D2D_SIZE_F {
                            width: r,
                            height: r,
                        },
                        rotationAngle: 0.0,
                        sweepDirection: if clockwise {
                            D2D1_SWEEP_DIRECTION_CLOCKWISE
                        } else {
                            D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE
                        },
                        arcSize: D2D1_ARC_SIZE_SMALL,
                    }),
                    Seg::Close if open => {
                        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                        open = false;
                    }
                    _ => {}
                }
            }
            if open {
                sink.EndFigure(D2D1_FIGURE_END_OPEN);
            }
            sink.Close()?;
            let round = self.gfx.d2d_factory.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES1 {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 1.0,
                    ..Default::default()
                },
                None,
            )?;
            if fill {
                self.ctx.FillGeometry(&path, &self.brush, None);
            }
            self.ctx.DrawGeometry(&path, &self.brush, width, &round);
        }
        Ok(())
    }

    /// Draw one line of text with its top-left corner at (x, y).
    pub fn text(
        &self,
        text: &str,
        x: f32,
        y: f32,
        style: TextStyle,
        max_width: f32,
        c: Rgba,
    ) -> Result<()> {
        let layout = self.gfx.layout(text, style, max_width)?;
        self.set(c);
        // SAFETY: valid context between BeginDraw and EndDraw.
        unsafe {
            self.ctx.DrawTextLayout(
                Vector2 { x, y },
                &layout,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }
        Ok(())
    }

    pub fn measure(&self, text: &str, style: TextStyle) -> Result<(f32, f32)> {
        self.gfx.measure(text, style, f32::INFINITY)
    }

    /// Draw one icon-font glyph centred on (cx, cy).
    /// An icon centred on (cx, cy): the app's own drawing where it has one
    /// (`icons.rs`), otherwise the glyph from the system icon font.
    pub fn icon(&self, glyph: char, cx: f32, cy: f32, size: f32, c: Rgba) -> Result<()> {
        if crate::icons::draw(self, glyph, cx, cy, size, c)? {
            return Ok(());
        }
        let layout = self.gfx.icon_layout(glyph, size)?;
        let mut m = DWRITE_TEXT_METRICS::default();
        self.set(c);
        // SAFETY: valid out pointer; valid context between BeginDraw and EndDraw.
        unsafe {
            layout.GetMetrics(&mut m)?;
            self.ctx.DrawTextLayout(
                Vector2 {
                    x: cx - m.width * 0.5,
                    y: cy - m.height * 0.5,
                },
                &layout,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
        }
        Ok(())
    }
}
