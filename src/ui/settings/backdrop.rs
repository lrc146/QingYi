//! 设置窗口、翻译窗口和工具条背后的那一层。
//!
//! 每个宿主窗口下面贴一个没有重定向位图的衬底窗口，内容全部交给 Windows 合成器：
//! 宿主背景画刷取窗口后面的画面，高斯模糊后提一点饱和度，再用一个圆角矩形的几何
//! 裁剪把整块玻璃裁成圆角；四周是合成器画的一圈高光和投影，衬底窗口为此比宿主
//! 窗口四周各大出一圈。宿主窗口自己把整个矩形铺满，高光画在窗口外面那一圈。
//! 投影从窗口边缘起逐圈下移，下方衰减稍慢，最外圈在衬底范围内淡到透明。
//!
//! 壁纸：自己把桌面壁纸解码、缩小、模糊、提饱和度，压进可读范围后交给宿主窗口
//! 画（见 `wallpaper`），整个进程只读一次桌面。这时衬底窗口只画高光和投影。
use crate::{
    platform::win,
    ui::theme::{self, Theme},
};
use std::{cell::{Cell, RefCell}, path::Path, ptr::null};
use windows::core::{h, implement, w, Interface, GUID, HSTRING, PCWSTR, PWSTR};
use windows::Foundation::{IPropertyValue, PropertyValue};
use windows::Foundation::Numerics::{Vector2, Vector3};
use windows::Graphics::Effects::{
    IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectSource_Impl, IGraphicsEffect_Impl,
};
use windows::System::DispatcherQueueController;
use windows::UI::Color;
use windows::UI::Composition::{
    Compositor, CompositionBackdropBrush, CompositionColorBrush, CompositionEffectBrush,
    CompositionEffectSourceParameter, CompositionGeometricClip, CompositionLinearGradientBrush,
    CompositionRoundedRectangleGeometry, CompositionSpriteShape, CompositionTarget, ContainerVisual,
    ShapeVisual, SpriteVisual,
};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::Win32::{
    Foundation::{
        BOOL, COLORREF, E_INVALIDARG, GENERIC_READ, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
    },
    Graphics::{
        Direct2D::{CLSID_D2D1GaussianBlur, CLSID_D2D1Saturation},
        Gdi::*,
        Imaging::*,
    },
    System::{
        Com::*,
        Registry::*,
        WinRT::{
            Composition::ICompositorDesktopInterop,
            CreateDispatcherQueueController, DispatcherQueueOptions, DQTAT_COM_STA,
            DQTYPE_THREAD_CURRENT, RoInitialize, RO_INIT_SINGLETHREADED,
            Graphics::Direct2D::{
                GRAPHICS_EFFECT_PROPERTY_MAPPING, IGraphicsEffectD2D1Interop,
                IGraphicsEffectD2D1Interop_Impl,
            },
        },
    },
    UI::{HiDpi::GetDpiForWindow, Shell::*, WindowsAndMessaging::*},
};

/// 取样步长：按 1/8 缩小后再模糊，9 的半径相当于屏幕上的 72 像素。
const STEP: i32 = 8;
const RADIUS: usize = 9;
/// 模糊会把颜色冲淡；模糊之后再把饱和度提回来一些。
const VIVID: f32 = 1.4;
const CLASS: &str = "QingYiUnder";
/// 实时磨砂的高斯偏差（逻辑像素），按窗口的 DPI 换算成物理像素。
const SIGMA: f32 = 24.0;
/// 投影向外延伸的逻辑像素：衬底窗口要比宿主窗口四周各大出这么多。
const REACH: f32 = 40.0;
/// 外圈下移量预留在 REACH 内，内圈从边缘起渐移，不在底部堆出等浓度的黑带。
const DROP: f32 = 8.0;
const SHADOW_RADIUS: f32 = REACH - DROP;
const SHADOW_STEPS: usize = SHADOW_RADIUS as usize;
/// `DWMWA_USE_HOSTBACKDROPBRUSH`：宿主背景画刷要这个属性才给窗口后面的画面。
const USE_HOST_BACKDROP: u32 = 17;
/// `DWMWA_EXCLUDED_FROM_PEEK`：不参与"显示桌面"和 Win+Tab 的预览。
const EXCLUDED_FROM_PEEK: u32 = 11;

#[link(name = "dwmapi")]
extern "system" {
    #[link_name = "DwmSetWindowAttribute"]
    fn set_window_attribute(h: HWND, attribute: u32, value: *const u32, size: u32) -> i32;
}

thread_local! {
    /// 衬底窗口，每个宿主窗口一个。
    static LAYERS: RefCell<Vec<Layer>> = const { RefCell::new(Vec::new()) };
    /// 调度队列的控制器。合成器只能建在有队列的线程上，控制器要活到进程结束。
    static QUEUE: RefCell<Option<DispatcherQueueController>> = const { RefCell::new(None) };
    /// 壁纸只读一次：第一次用到时解码好就定下来（显示器矩形，和铺满后按 1/8 取样的那张图），
    /// 之后不再查壁纸换了没有，也不再解码。
    static PICTURE: RefCell<Option<(RECT, Frame)>> = const { RefCell::new(None) };
    /// 上一次记下的材质：中间切过别的外观，切回壁纸时快照要重读一次。
    static LAST: Cell<Option<theme::Material>> = const { Cell::new(None) };
}

/// 合成器的效果节点：只告诉它用哪个 Direct2D 效果、属性是什么。
enum Value {
    F32(f32),
    U32(u32),
}

#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct Effect {
    id: GUID,
    values: Vec<Value>,
    source: IGraphicsEffectSource,
}

impl Effect {
    /// 高斯模糊：偏差、优化（均衡）、边界（硬边，透明不会从边上渗进来）。
    fn blur(source: IGraphicsEffectSource, sigma: f32) -> IGraphicsEffect {
        Effect {
            id: CLSID_D2D1GaussianBlur,
            values: vec![Value::F32(sigma), Value::U32(1), Value::U32(1)],
            source,
        }
        .into()
    }
    fn saturation(source: IGraphicsEffectSource, amount: f32) -> IGraphicsEffect {
        Effect {
            id: CLSID_D2D1Saturation,
            values: vec![Value::F32(amount)],
            source,
        }
        .into()
    }
}

impl IGraphicsEffect_Impl for Effect_Impl {
    fn Name(&self) -> windows::core::Result<HSTRING> {
        Ok(HSTRING::new())
    }
    fn SetName(&self, _: &HSTRING) -> windows::core::Result<()> {
        Ok(())
    }
}
impl IGraphicsEffectSource_Impl for Effect_Impl {}
impl IGraphicsEffectD2D1Interop_Impl for Effect_Impl {
    fn GetEffectId(&self) -> windows::core::Result<GUID> {
        Ok(self.id)
    }
    fn GetNamedPropertyMapping(
        &self,
        _: &PCWSTR,
        _: *mut u32,
        _: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> windows::core::Result<()> {
        Err(E_INVALIDARG.into())
    }
    fn GetPropertyCount(&self) -> windows::core::Result<u32> {
        Ok(self.values.len() as u32)
    }
    fn GetProperty(&self, i: u32) -> windows::core::Result<IPropertyValue> {
        match self.values.get(i as usize) {
            Some(Value::F32(v)) => PropertyValue::CreateSingle(*v)?.cast(),
            Some(Value::U32(v)) => PropertyValue::CreateUInt32(*v)?.cast(),
            None => Err(E_INVALIDARG.into()),
        }
    }
    fn GetSource(&self, _: u32) -> windows::core::Result<IGraphicsEffectSource> {
        Ok(self.source.clone())
    }
    fn GetSourceCount(&self) -> windows::core::Result<u32> {
        Ok(1)
    }
}

/// 贴在宿主窗口下面的那一层：一个没有重定向位图的窗口，内容和形状都由合成器画。
struct Layer {
    owner: HWND,
    window: HWND,
    compositor: Compositor,
    _target: DesktopWindowTarget,
    /// 投影：一圈套一圈的圆角矩形，每一圈一个很淡的黑色。
    shadow: ShapeVisual,
    shadow_geo: Vec<CompositionRoundedRectangleGeometry>,
    shadow_shapes: Vec<CompositionSpriteShape>,
    shadow_dark: bool,
    /// 圆角裁剪里的那块玻璃。
    body: ContainerVisual,
    _clip: CompositionGeometricClip,
    geo: CompositionRoundedRectangleGeometry,
    visual: SpriteVisual,
    /// 窗口后面的画面，合成器实时取样。
    behind: CompositionBackdropBrush,
    /// 模糊后提饱和度的效果画刷；深浅色换了要重做。
    brush: Option<CompositionEffectBrush>,
    /// 边缘那一圈高光。
    rim: ShapeVisual,
    line: CompositionRoundedRectangleGeometry,
    stroke: CompositionSpriteShape,
    rim_key: (u32, u32),
    dark: bool,
    sigma: f32,
    /// 宿主窗口的圆角半径（逻辑像素）。
    radius: i32,
    /// 这一层现在画不画模糊。
    blurred: bool,
}

impl Layer {
    /// 建好这一层。任何一步失败都拆掉窗口重来，交给调用方退回模糊壁纸。
    fn create(owner: HWND) -> Option<Layer> {
        unsafe {
            // 合成器要在初始化过 WinRT、并且有调度队列的线程上创建。
            if !queue() {
                return None;
            }
            let compositor = Compositor::new().ok()?;
            win::register_class(CLASS, Some(under_proc), None, None);
            let window = win::create(
                WS_EX_NOREDIRECTIONBITMAP
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TRANSPARENT
                    | WS_EX_LAYERED,
                CLASS,
                "",
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                0,
                None,
            );
            if window.0.is_null() {
                return None;
            }
            let _ = SetLayeredWindowAttributes(window, COLORREF(0), 255, LWA_ALPHA);
            let on: u32 = 1;
            let _ = set_window_attribute(window, USE_HOST_BACKDROP, &on, 4);
            let _ = set_window_attribute(window, EXCLUDED_FROM_PEEK, &on, 4);
            let made = (|| {
                let interop = compositor.cast::<ICompositorDesktopInterop>().ok()?;
                let target = interop.CreateDesktopWindowTarget(window, BOOL(0)).ok()?;
                let root: CompositionTarget = target.cast().ok()?;
                // 投影：形状是圆角矩形，一圈套一圈，颜色和浓度见 `shadow_brush`。
                let dark = theme::get().dark;
                let shadow = compositor.CreateShapeVisual().ok()?;
                let shapes = shadow.Shapes().ok()?;
                let mut shadow_geo = Vec::with_capacity(SHADOW_STEPS);
                let mut shadow_shapes = Vec::with_capacity(SHADOW_STEPS);
                for alpha in shadow_alphas(dark) {
                    let geo = compositor.CreateRoundedRectangleGeometry().ok()?;
                    let shape = compositor.CreateSpriteShapeWithGeometry(&geo).ok()?;
                    shape.SetFillBrush(&shadow_brush(&compositor, alpha)?).ok()?;
                    shapes.Append(&shape).ok()?;
                    shadow_geo.push(geo);
                    shadow_shapes.push(shape);
                }
                let body = compositor.CreateContainerVisual().ok()?;
                let geo = compositor.CreateRoundedRectangleGeometry().ok()?;
                let clip = compositor.CreateGeometricClipWithGeometry(&geo).ok()?;
                body.SetClip(&clip).ok()?;
                let visual = compositor.CreateSpriteVisual().ok()?;
                body.Children().ok()?.InsertAtTop(&visual).ok()?;
                let behind = compositor.CreateHostBackdropBrush().ok()?;
                let rim = compositor.CreateShapeVisual().ok()?;
                let line = compositor.CreateRoundedRectangleGeometry().ok()?;
                let stroke = compositor.CreateSpriteShapeWithGeometry(&line).ok()?;
                stroke.SetStrokeThickness(1.0).ok()?;
                rim.Shapes().ok()?.Append(&stroke).ok()?;
                let tree = compositor.CreateContainerVisual().ok()?;
                let kids = tree.Children().ok()?;
                kids.InsertAtTop(&shadow).ok()?;
                kids.InsertAtTop(&body).ok()?;
                kids.InsertAtTop(&rim).ok()?;
                root.SetRoot(&tree).ok()?;
                Some(Layer {
                    owner,
                    window,
                    compositor,
                    _target: target,
                    shadow,
                    shadow_geo,
                    shadow_shapes,
                    shadow_dark: dark,
                    body,
                    _clip: clip,
                    geo,
                    visual,
                    behind,
                    brush: None,
                    rim,
                    line,
                    stroke,
                    rim_key: (0, 0),
                    dark: theme::get().dark,
                    sigma: 0.,
                    radius: 0,
                    blurred: false,
                })
            })();
            if made.is_none() {
                let _ = DestroyWindow(window);
            }
            made
        }
    }

    /// 让这一层跟着宿主窗口走：位置、大小、圆角、层叠顺序和可见性。
    /// 合成器哪一步不干了就返回 false，调用方好退回模糊壁纸。
    fn follow(&mut self) -> bool {
        unsafe {
            let owner = self.owner;
            if !win::visible(owner) || IsIconic(owner).as_bool() {
                win::hide(self.window);
                return true;
            }
            let r = win::window_rect(owner);
            let (w, hgt) = (r.right - r.left, r.bottom - r.top);
            if w <= 0 || hgt <= 0 {
                return true;
            }
            let scale = GetDpiForWindow(owner).max(96) as f32 / 96.0;
            let reach = (REACH * scale).round() as i32;
            // hWndInsertAfter 在被移动的窗口之上：这一层紧贴在宿主窗口下面，
            // 四周各大出一圈给投影。
            let _ = SetWindowPos(
                self.window,
                Some(&owner),
                r.left - reach,
                r.top - reach,
                w + reach * 2,
                hgt + reach * 2,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let zoomed = IsZoomed(owner).as_bool();
            let radius = if zoomed {
                0.
            } else {
                (self.radius as f32 * scale).min(hgt as f32 / 2.)
            };
            let size = Vector2 { X: w as f32, Y: hgt as f32 };
            let overlay = Vector2 {
                X: (w + reach * 2) as f32,
                Y: (hgt + reach * 2) as f32,
            };
            let corner = Vector2 { X: radius, Y: radius };
            let origin = Vector2 { X: reach as f32, Y: reach as f32 };
            let at = Vector3 { X: reach as f32, Y: reach as f32, Z: 0. };
            let t = theme::get();
            let mut ok = self.geo.SetOffset(origin).is_ok()
                && self.geo.SetSize(size).is_ok()
                && self.geo.SetCornerRadius(corner).is_ok()
                && self.visual.SetOffset(at).is_ok()
                && self.visual.SetSize(size).is_ok()
                && self.body.SetIsVisible(self.blurred).is_ok();
            // 投影：每一圈都比窗口大一圈，整体略微下移；最大化时没有。
            if self.shadow_dark != t.dark {
                for (shape, alpha) in self.shadow_shapes.iter().zip(shadow_alphas(t.dark)) {
                    let Some(brush) = shadow_brush(&self.compositor, alpha) else {
                        return false;
                    };
                    if shape.SetFillBrush(&brush).is_err() {
                        return false;
                    }
                }
                self.shadow_dark = t.dark;
            }
            for (k, geo) in self.shadow_geo.iter().enumerate() {
                let fraction = (k + 1) as f32 / SHADOW_STEPS as f32;
                let d = SHADOW_RADIUS * fraction * scale;
                let down = DROP * fraction * scale;
                ok = ok
                    && geo
                        .SetOffset(Vector2 { X: reach as f32 - d, Y: reach as f32 - d + down })
                        .is_ok()
                    && geo
                        .SetSize(Vector2 { X: w as f32 + 2. * d, Y: hgt as f32 + 2. * d })
                        .is_ok()
                    && geo
                        .SetCornerRadius(Vector2 { X: radius + d, Y: radius + d })
                        .is_ok();
            }
            ok = ok
                && self.shadow.SetSize(overlay).is_ok()
                && self.shadow.SetIsVisible(!zoomed).is_ok();
            // 高光：贴着窗口边缘的一像素描边，上面亮、下面暗。
            let (top, bottom) = t.rim();
            if self.rim_key != (top, bottom) {
                let Some(brush) = rim_brush(&self.compositor, top, bottom) else {
                    return false;
                };
                if self.stroke.SetStrokeBrush(&brush).is_err() {
                    return false;
                }
                self.rim_key = (top, bottom);
            }
            // 高光画在窗口外面那一圈：宿主窗口把整个矩形铺满，衬底里不再有透出来的缝。
            let ring = Vector2 { X: radius + 0.5, Y: radius + 0.5 };
            ok = ok
                && self
                    .rim
                    .SetOffset(Vector3 { X: at.X - 1., Y: at.Y - 1., Z: 0. })
                    .is_ok()
                && self.rim.SetSize(Vector2 { X: w as f32 + 2., Y: hgt as f32 + 2. }).is_ok()
                && self.rim.SetIsVisible(!zoomed).is_ok()
                && self.line.SetOffset(Vector2 { X: 0.5, Y: 0.5 }).is_ok()
                && self.line.SetSize(Vector2 { X: w as f32 + 1., Y: hgt as f32 + 1. }).is_ok()
                && self.line.SetCornerRadius(ring).is_ok();
            if self.blurred {
                let sigma = SIGMA * scale;
                if self.brush.is_none() || (t.dark, sigma) != (self.dark, self.sigma) {
                    let Some(brush) = brush_for(&self.compositor, &self.behind, t.dark, sigma)
                    else {
                        return false;
                    };
                    if self.visual.SetBrush(&brush).is_err() {
                        return false;
                    }
                    self.brush = Some(brush);
                    self.dark = t.dark;
                    self.sigma = sigma;
                }
            }
            ok
        }
    }
}

/// d 从靠窗处算起。接触影集中在前 9px；环境影的值、一阶和二阶导数在外沿都归零。
fn falloff(d: f32, dark: bool) -> f32 {
    let x = (d / SHADOW_RADIUS).clamp(0., 1.);
    let soft = 0.135 * (1. - x).powi(3) * (1. + 1.5 * x);
    let tight = 0.155 * (1. - d / 9.).max(0.).powi(2);
    (soft + tight) * if dark { 1.30 } else { 1. }
}

/// 从外向内反算每层的 alpha。用已量化的实际叠加值做下一步的基准，
/// 避免外圈每步不足半个色阶时被连续舍去，或累积成一圈偏深的灰边。
fn shadow_alphas(dark: bool) -> [u8; SHADOW_STEPS] {
    let mut layers = [0; SHADOW_STEPS];
    let mut covered = 0.;
    for (i, alpha) in layers.iter_mut().enumerate().rev() {
        let d = (i as f32 + 0.5) * SHADOW_RADIUS / SHADOW_STEPS as f32;
        let needed = (falloff(d, dark) - covered) / (1. - covered);
        *alpha = (needed.clamp(0., 1.) * 255.).round() as u8;
        covered += (1. - covered) * (*alpha as f32 / 255.);
    }
    layers
}

fn shadow_brush(compositor: &Compositor, alpha: u8) -> Option<CompositionColorBrush> {
    compositor
        .CreateColorBrushWithColor(Color { A: alpha, R: 0, G: 0, B: 0 })
        .ok()
}

#[cfg(test)]
#[test]
fn shadow_reaches_transparency_without_a_hard_edge() {
    for dark in [false, true] {
        let mut covered = 0.;
        for (i, alpha) in shadow_alphas(dark).into_iter().enumerate().rev() {
            let outer = covered;
            covered += (1. - covered) * (alpha as f32 / 255.);
            let d = (i as f32 + 0.5) * SHADOW_RADIUS / SHADOW_STEPS as f32;
            assert!((covered - falloff(d, dark)).abs() <= 0.501 / 255.);
            if d > 0.75 * SHADOW_RADIUS {
                assert!(covered < 0.006 && alpha <= 1);
            }
            if d > 0.90 * SHADOW_RADIUS {
                assert_eq!(covered, 0.);
            }
            if d < 9. {
                assert!(covered > outer);
            }
        }
        assert!((0.24..0.38).contains(&covered));
    }
}

/// 主题颜色（0xRRGGBBAA）换成合成器的颜色。
fn color(c: u32) -> Color {
    Color {
        A: (c & 255) as u8,
        R: (c >> 24) as u8,
        G: (c >> 16) as u8,
        B: (c >> 8) as u8,
    }
}

/// 一圈高光：上面亮、下面暗。
fn rim_brush(compositor: &Compositor, top: u32, bottom: u32) -> Option<CompositionLinearGradientBrush> {
    let brush = compositor.CreateLinearGradientBrush().ok()?;
    brush.SetStartPoint(Vector2 { X: 0., Y: 0. }).ok()?;
    brush.SetEndPoint(Vector2 { X: 0., Y: 1. }).ok()?;
    let stops = brush.ColorStops().ok()?;
    stops
        .Append(&compositor.CreateColorGradientStopWithOffsetAndColor(0., color(top)).ok()?)
        .ok()?;
    stops
        .Append(&compositor.CreateColorGradientStopWithOffsetAndColor(1., color(bottom)).ok()?)
        .ok()?;
    Some(brush)
}

/// 模糊窗口后面的画面，再把颜色提回来一些。
fn brush_for(
    compositor: &Compositor,
    behind: &CompositionBackdropBrush,
    dark: bool,
    sigma: f32,
) -> Option<CompositionEffectBrush> {
    let src = CompositionEffectSourceParameter::Create(h!("behind")).ok()?;
    let src: IGraphicsEffectSource = src.cast().ok()?;
    let blur: IGraphicsEffectSource = Effect::blur(src, sigma).cast().ok()?;
    let fx = Effect::saturation(blur, if dark { 1.55 } else { 1.35 });
    let factory = compositor.CreateEffectFactory(&fx).ok()?;
    let brush = factory.CreateBrush().ok()?;
    brush.SetSourceParameter(h!("behind"), behind).ok()?;
    Some(brush)
}

/// 合成器要求创建它的线程上有调度队列。队列是线程上的单例，控制器要一直留着。
fn queue() -> bool {
    QUEUE.with(|q| {
        let mut slot = q.borrow_mut();
        if slot.is_none() {
            unsafe {
                let _ = RoInitialize(RO_INIT_SINGLETHREADED);
            }
            *slot = unsafe {
                CreateDispatcherQueueController(DispatcherQueueOptions {
                    dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
                    threadType: DQTYPE_THREAD_CURRENT,
                    apartmentType: DQTAT_COM_STA,
                })
            }
            .ok();
        }
        slot.is_some()
    })
}

/// 成对初始化 COM。线程上已经有单元模型时（启动时为合成器建的那一次）不能把它拆掉，
/// 否则毛玻璃用的合成器会跟着失效。
unsafe fn com() -> bool {
    let (mut kind, mut qualifier) = (APTTYPE(0), APTTYPEQUALIFIER(0));
    if CoGetApartmentType(&mut kind, &mut qualifier).is_ok() {
        return false;
    }
    CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok()
}

/// 磨砂层没有重定向位图：内容全部由合成器画，这里什么都不画。
unsafe extern "system" fn under_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(h, &mut ps);
            let _ = EndPaint(h, &ps);
            LRESULT(0)
        }
        // 圆角裁掉的地方不拦点击。
        WM_NCHITTEST => LRESULT(-1),
        _ => DefWindowProcW(h, msg, w, l),
    }
}

/// 应用启动时在主线程上建好调度队列：合成器只能建在有队列的线程上。
pub fn prepare() {
    queue();
}

/// 给宿主窗口挂上衬底并让它贴住窗口。毛玻璃时它还负责模糊，壁纸和纯色时只画高光和
/// 投影。系统给不了合成器时返回 false。
pub fn attach(owner: HWND, radius: i32, blurred: bool) -> bool {
    let ready = LAYERS.with(|l| {
        let mut l = l.borrow_mut();
        if !l.iter().any(|x| x.owner == owner) {
            let Some(layer) = Layer::create(owner) else {
                return false;
            };
            l.push(layer);
        }
        let Some(layer) = l.iter_mut().find(|x| x.owner == owner) else {
            return false;
        };
        layer.radius = radius;
        layer.blurred = blurred;
        layer.follow()
    });
    if !ready {
        // 合成器哪一步没成：连窗口一起拆掉，下一次从头再来。
        destroy(owner);
    }
    ready
}

/// 让衬底和宿主窗口重合。合成器不干了就拆掉并返回 false，调用方好让宿主重画背景。
pub fn sync(owner: HWND) -> bool {
    let ok = LAYERS.with(|l| {
        let mut l = l.borrow_mut();
        match l.iter_mut().find(|x| x.owner == owner) {
            Some(layer) => layer.follow(),
            None => true,
        }
    });
    if !ok {
        destroy(owner);
    }
    ok
}

/// 衬底整体的不透明度（0~255）。宿主窗口淡出时衬底要跟着淡，
/// 否则玻璃、高光和投影会留在原地。
pub fn fade(owner: HWND, level: u8) {
    let k = (level as f32 / 255.).clamp(0., 1.);
    LAYERS.with(|l| {
        if let Some(layer) = l.borrow().iter().find(|x| x.owner == owner) {
            let _ = layer.shadow.SetOpacity(k);
            let _ = layer.body.SetOpacity(k);
            let _ = layer.rim.SetOpacity(k);
        }
    });
}

/// 宿主窗口暂时不用衬底：藏起来，留着复用。
pub fn detach(owner: HWND) {
    LAYERS.with(|l| {
        if let Some(layer) = l.borrow().iter().find(|x| x.owner == owner) {
            win::hide(layer.window);
        }
    });
}

/// 宿主窗口销毁时一并销毁衬底。
pub fn destroy(owner: HWND) {
    LAYERS.with(|l| {
        let mut l = l.borrow_mut();
        if let Some(i) = l.iter().position(|x| x.owner == owner) {
            let layer = l.remove(i);
            unsafe {
                let _ = DestroyWindow(layer.window);
            }
        }
    });
}

/// 一小块画面：自上而下、不透明的 BGRA。
pub struct Frame {
    pub w: usize,
    pub h: usize,
    pub bgra: Vec<u8>,
}

impl Frame {
    /// 三次盒式模糊，接近高斯且很快。
    fn blur(&mut self, radius: usize) {
        let (w, h) = (self.w, self.h);
        if w == 0 || h == 0 || radius == 0 {
            return;
        }
        let mut tmp = vec![0u8; self.bgra.len()];
        let pass = |src: &[u8], dst: &mut [u8], n: usize, lines: usize, step: usize, line: usize| {
            for l in 0..lines {
                let at = |i: isize| l * line + (i.clamp(0, n as isize - 1) as usize) * step;
                for c in 0..4 {
                    let r = radius as isize;
                    let mut sum: u32 = (-r..=r).map(|i| src[at(i) + c] as u32).sum();
                    for i in 0..n as isize {
                        dst[at(i) + c] = (sum / (2 * r as u32 + 1)) as u8;
                        sum = sum + src[at(i + r + 1) + c] as u32 - src[at(i - r) + c] as u32;
                    }
                }
            }
        };
        for _ in 0..3 {
            pass(&self.bgra, &mut tmp, w, h, 4, w * 4);
            pass(&tmp, &mut self.bgra, h, w, w * 4, 4);
        }
    }
    /// 模糊会把颜色冲淡，把饱和度提回来一些。
    fn vivid(&mut self, k: f32) {
        for p in self.bgra.chunks_exact_mut(4) {
            let avg = (p[0] as f32 + p[1] as f32 + p[2] as f32) / 3.;
            for c in &mut p[..3] {
                *c = (avg + (*c as f32 - avg) * k).round().clamp(0., 255.) as u8;
            }
        }
    }
    /// 把每个像素压进可读范围，见 `Theme::settle`。
    fn settle(&mut self, t: Theme) {
        for p in self.bgra.chunks_exact_mut(4) {
            let c = t.settle((p[2] as u32) << 16 | (p[1] as u32) << 8 | p[0] as u32);
            p[0] = c as u8;
            p[1] = (c >> 8) as u8;
            p[2] = (c >> 16) as u8;
        }
    }
    /// 双线性放大到 (w, h)。边缘按最近的像素延展，不会采到画面外面。
    fn scale_to(&self, w: usize, h: usize) -> Frame {
        if w == 0 || h == 0 || self.w == 0 || self.h == 0 {
            let (w, h) = (w.max(1), h.max(1));
            return Frame { w, h, bgra: vec![0; w * h * 4] };
        }
        // 每一列、每一行取哪两个像素、各占多少（按 256 分之一算）。
        let axis = |n: usize, from: usize| -> Vec<(usize, usize, u32)> {
            (0..n)
                .map(|i| {
                    let f = ((i as f32 + 0.5) * from as f32 / n as f32 - 0.5)
                        .clamp(0., from as f32 - 1.);
                    let a = f.floor() as usize;
                    (a, (a + 1).min(from - 1), ((f - a as f32) * 256.).round() as u32)
                })
                .collect()
        };
        let cols = axis(w, self.w);
        let rows = axis(h, self.h);
        let mut bgra = Vec::with_capacity(w * h * 4);
        for (y0, y1, wy) in rows {
            for (x0, x1, wx) in &cols {
                for c in 0..4 {
                    let at = |i: usize, j: usize| self.bgra[(j * self.w + i) * 4 + c] as u32;
                    let top = at(*x0, y0) * (256 - wx) + at(*x1, y0) * wx;
                    let bottom = at(*x0, y1) * (256 - wx) + at(*x1, y1) * wx;
                    bgra.push(((top * (256 - wy) + bottom * wy + 32768) >> 16).min(255) as u8);
                }
            }
        }
        Frame { w, h, bgra }
    }
    /// GPUI RenderImage 直接使用自上而下的 BGRA；移交缓冲区，不经 BMP 或全局资源缓存。
    pub fn render(self) -> Option<std::sync::Arc<gpui::RenderImage>> {
        let data = image::RgbaImage::from_raw(self.w.try_into().ok()?, self.h.try_into().ok()?, self.bgra)?;
        Some(std::sync::Arc::new(gpui::RenderImage::new([image::Frame::new(data)])))
    }
}

pub struct WallpaperImage {
    theme: Theme,
    image: std::sync::Arc<gpui::RenderImage>,
    preview: Option<(Theme, std::sync::Arc<gpui::RenderImage>)>,
    pub handoff: bool,
}
impl WallpaperImage {
    fn discard_preview(&mut self, w: &mut gpui::Window) {
        if let Some((_, image)) = self.preview.take() { let _ = w.drop_image(image); }
    }
    // 预览使用现有桌面快照，先缩小再校正亮度；只保留本帧和原始图，取消无需重建。
    pub fn display(&mut self, h: HWND, t: Theme, w: &mut gpui::Window) -> std::sync::Arc<gpui::RenderImage> {
        if self.theme.same_wallpaper_as(&t) || theme::committed() == t {
            self.discard_preview(w);
            return self.image.clone();
        }
        if let Some((_, image)) = self.preview.as_ref().filter(|(old, _)| old.same_wallpaper_as(&t)) {
            return image.clone();
        }
        self.discard_preview(w);
        if let Some(mut frame) = wallpaper(h) {
            frame.blur(RADIUS);
            frame.vivid(VIVID);
            let mut small = frame.scale_to(frame.w.min(64), frame.h.min(48));
            small.settle(t);
            if let Some(image) = small.scale_to(small.w * 4, small.h * 4).render() {
                self.preview = Some((t, image.clone()));
                return image;
            }
        }
        self.image.clone()
    }
}

/// 先准备好可同步绘制的像素，再替换旧图。相同的校正参数不分配新纹理。
pub fn refresh_image(slot: &mut Option<WallpaperImage>, h: HWND, t: Theme, live: bool,
                     was_live: bool, w: &mut gpui::Window) -> bool {
    if let Some(pic) = slot.as_mut() { pic.discard_preview(w); }
    update_wallpaper(slot, t, live, was_live, || window_image(h, t), |old| {
        let _ = w.drop_image(old);
    })
}

pub fn can_finish_handoff(painted: bool, material: theme::Material) -> bool {
    painted && material == theme::Material::Wallpaper
}

fn update_wallpaper(slot: &mut Option<WallpaperImage>, t: Theme, live: bool, was_live: bool,
                    prepare: impl FnOnce() -> Option<std::sync::Arc<gpui::RenderImage>>,
                    release: impl FnOnce(std::sync::Arc<gpui::RenderImage>)) -> bool {
    let next = if live || t.solid {
        None
    } else if let Some(old) = slot.as_ref().filter(|old| t.same_wallpaper_as(&old.theme)) {
        return old.handoff;
    } else {
        let handoff = was_live || slot.as_ref().is_some_and(|old| old.handoff);
        prepare().map(|image| WallpaperImage { theme: t, image, preview: None, handoff })
    };
    if let Some(old) = std::mem::replace(slot, next) {
        release(old.image);
    }
    slot.as_ref().is_some_and(|image| image.handoff)
}

/// 保留一比一边缘，避免图集线性采样将相邻图块带入圆角。
fn window_image(h: HWND, t: Theme) -> Option<std::sync::Arc<gpui::RenderImage>> {
    let frame = painted(h, t)?;
    let r = win::window_rect(h);
    let (w, hgt) = ((r.right - r.left).max(1) as usize, (r.bottom - r.top).max(1) as usize);
    frame.scale_to(w, hgt).render()
}

#[test]
fn wallpaper_handoff_reuses_and_releases_only_superseded_images() {
    let mut slot = None;
    let made = Cell::new(0);
    let freed = Cell::new(0);
    let prepare = || {
        made.set(made.get() + 1);
        Frame { w: 2, h: 2, bgra: vec![255; 16] }.render()
    };
    let release = |_: std::sync::Arc<gpui::RenderImage>| freed.set(freed.get() + 1);
    let mut t = theme::get();
    t.solid = false;
    t.material = theme::Material::Wallpaper;
    for _ in 0..128 {
        assert!(update_wallpaper(&mut slot, t, false, true, prepare, release));
        assert!(update_wallpaper(&mut slot, t, false, false, prepare, release));
        assert_eq!(made.get(), freed.get() + 1);
        let image = slot.as_mut().unwrap();
        assert!(std::mem::take(&mut image.handoff));
        assert!(!update_wallpaper(&mut slot, t, false, false, prepare, release));
        assert!(can_finish_handoff(slot.is_some(), t.material));
        assert!(!can_finish_handoff(slot.is_some(), theme::Material::Glass));
        assert!(!update_wallpaper(&mut slot, t, true, false, prepare, release));
        assert!(slot.is_none());
        assert_eq!(made.get(), freed.get());
    }
    assert_eq!(made.get(), 128);
    assert!(!update_wallpaper(&mut slot, t, false, true, || None, release));
    assert!(!can_finish_handoff(slot.is_some(), t.material));
}

#[test]
fn direct_wallpaper_pixels_are_top_down_bgra_and_released() {
    let mut old = std::sync::Weak::new();
    for i in 0..128 {
        let pixels = vec![0, i, 255, 255, 255, 0, i, 255];
        let pic = Frame { w: 1, h: 2, bgra: pixels.clone() }.render().unwrap();
        assert_eq!(pic.as_bytes(0), Some(pixels.as_slice()));
        assert!(old.upgrade().is_none());
        old = std::sync::Arc::downgrade(&pic);
    }
    assert!(old.upgrade().is_none());
}

/// 同样的处理，但把结果留在内存里，给不经过 GPUI 的窗口用。
pub fn painted(h: HWND, t: Theme) -> Option<Frame> {
    let mut frame = wallpaper(h)?;
    frame.blur(RADIUS);
    frame.vivid(VIVID);
    frame.settle(t);
    Some(frame)
}

/// 桌面壁纸在窗口矩形处的那一块，按 1/8 缩小。
///
/// 记下现在的材质。上一次不是壁纸而这次是，说明刚从别的外观切回壁纸：丢掉快照，
/// 下一次画壁纸时重读一次桌面。窗口每次刷新衬底时都记一次，所以一次切换只重读一次。
pub fn material(t: Theme) {
    PICTURE.with(|p| {
        if t.material == theme::Material::Wallpaper && LAST.get() != Some(theme::Material::Wallpaper) {
            *p.borrow_mut() = None;
        }
        LAST.set(Some(t.material));
    });
}

/// 壁纸整个进程只读一次：第一次有窗口要画壁纸时解码好（`snapshot`），之后一律从那
/// 一张图里裁。换了壁纸、换了显示器、窗口怎么动都不会再读桌面。
pub fn wallpaper(h: HWND) -> Option<Frame> {
    let r = win::window_rect(h);
    PICTURE.with(|p| {
        let mut slot = p.borrow_mut();
        if slot.is_none() {
            *slot = snapshot(h);
        }
        let (mon, full) = slot.as_ref()?;
        let (x, y) = ((r.left - mon.left) / STEP, (r.top - mon.top) / STEP);
        let (cw, ch) = (
            ((r.right - r.left).max(1) / STEP).max(1) as usize,
            ((r.bottom - r.top).max(1) / STEP).max(1) as usize,
        );
        let mut bgra = Vec::with_capacity(cw * ch * 4);
        for row in 0..ch {
            let sy = (y + row as i32).clamp(0, full.h as i32 - 1) as usize;
            for col in 0..cw {
                let sx = (x + col as i32).clamp(0, full.w as i32 - 1) as usize;
                let at = (sy * full.w + sx) * 4;
                bgra.extend_from_slice(&full.bgra[at..at + 4]);
            }
        }
        Some(Frame { w: cw, h: ch, bgra })
    })
}

/// 读一次壁纸：窗口所在显示器上铺满后的画面，按 1/8 取样。读不到就留空，下一次
/// 有窗口要画壁纸时再试。
fn snapshot(h: HWND) -> Option<(RECT, Frame)> {
    let mon = monitor(h)?;
    let (mw, mh) = ((mon.right - mon.left).max(1), (mon.bottom - mon.top).max(1));
    let (w, hgt) = ((mw / STEP).max(1) as usize, (mh / STEP).max(1) as usize);
    let centre = POINT {
        x: (mon.left + mon.right) / 2,
        y: (mon.top + mon.bottom) / 2,
    };
    let src = source(centre)?;
    Some((mon, picture(&src, w, hgt)?))
}

fn monitor(h: HWND) -> Option<RECT> {
    unsafe {
        let m = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(m, &mut info).as_bool().then_some(info.rcMonitor)
    }
}

enum Source {
    File(String),
    Colour(u32),
}

/// 当前显示器上的壁纸。取不到桌面壁纸对象时退回注册表。
fn source(at: POINT) -> Option<Source> {
    unsafe {
        let owned = com();
        let out = desktop(at).or_else(|| registry());
        if owned {
            CoUninitialize();
        }
        out
    }
}

unsafe fn desktop(at: POINT) -> Option<Source> {
    let d: IDesktopWallpaper = CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL).ok()?;
    let mut path = String::new();
    for i in 0..d.GetMonitorDevicePathCount().ok()? {
        let m = d.GetMonitorDevicePathAt(i).ok()?;
        let r = d.GetMonitorRECT(PCWSTR(m.0)).unwrap_or_default();
        let here = at.x >= r.left && at.x < r.right && at.y >= r.top && at.y < r.bottom;
        let p = if here {
            d.GetWallpaper(PCWSTR(m.0))
                .map(|p| unsafe { take(p) })
                .unwrap_or_default()
        } else {
            String::new()
        };
        CoTaskMemFree(Some(m.0 as _));
        if here {
            path = p;
            break;
        }
    }
    if path.is_empty() {
        path = d.GetWallpaper(PCWSTR::null())
            .map(|p| unsafe { take(p) })
            .unwrap_or_default();
    }
    if !path.is_empty() && Path::new(&path).is_file() {
        return Some(Source::File(path));
    }
    // 动态壁纸和 Windows 自己都会在这里留一份渲染好的桌面背景。
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let p = Path::new(&appdata).join(r"Microsoft\Windows\Themes\TranscodedWallpaper");
        if p.is_file() {
            return Some(Source::File(p.to_string_lossy().into_owned()));
        }
    }
    let c: COLORREF = d.GetBackgroundColor().ok()?;
    Some(Source::Colour(crate::ui::theme::bgr(c.0)))
}

unsafe fn take(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut len = 0;
    while *p.0.add(len) != 0 {
        len += 1;
    }
    let s = String::from_utf16_lossy(std::slice::from_raw_parts(p.0, len));
    CoTaskMemFree(Some(p.0 as _));
    s
}

unsafe fn registry() -> Option<Source> {
    if let Some(v) = reg_string(w!("Control Panel\\Desktop"), w!("WallPaper")) {
        if !v.is_empty() && Path::new(&v).is_file() {
            return Some(Source::File(v));
        }
    }
    // 纯色桌面：注册表里记的是 "r g b"。
    let v = reg_string(w!("Control Panel\\Colors"), w!("Background"))?;
    let mut c = v.split_whitespace().filter_map(|n| n.parse::<u32>().ok());
    match (c.next(), c.next(), c.next()) {
        (Some(r), Some(g), Some(b)) if r < 256 && g < 256 && b < 256 => {
            Some(Source::Colour(r << 16 | g << 8 | b))
        }
        _ => None,
    }
}

/// 桌面壁纸铺满显示器后的画面，按 (w, h) 取样。
fn picture(source: &Source, w: usize, h: usize) -> Option<Frame> {
    match source {
        Source::File(path) => decode(path, w, h),
        Source::Colour(c) => Some(Frame {
            w,
            h,
            bgra: [*c as u8, (*c >> 8) as u8, (*c >> 16) as u8, 255].repeat(w * h),
        }),
    }
}

/// 解码一张图片：铺满 (w, h) 后居中裁剪，和 Windows 填满屏幕的做法一致。
fn decode(path: &str, w: usize, h: usize) -> Option<Frame> {
    unsafe {
        // 界面线程未必初始化过 COM；这里成对初始化，失败说明它已用别的模型初始化过。
        let owned = com();
        let out = (|| {
            let f: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
            let d = f
                .CreateDecoderFromFilename(
                    &HSTRING::from(path),
                    None,
                    GENERIC_READ,
                    WICDecodeMetadataCacheOnDemand,
                )
                .ok()?;
            let frame = d.GetFrame(0).ok()?;
            let (mut iw, mut ih) = (0u32, 0u32);
            frame.GetSize(&mut iw, &mut ih).ok()?;
            if iw == 0 || ih == 0 {
                return None;
            }
            let k = (w as f64 / iw as f64).max(h as f64 / ih as f64);
            let (tw, th) = (
                (iw as f64 * k).round().max(1.) as u32,
                (ih as f64 * k).round().max(1.) as u32,
            );
            let scaler = f.CreateBitmapScaler().ok()?;
            scaler
                .Initialize(
                    &frame.cast::<IWICBitmapSource>().ok()?,
                    tw,
                    th,
                    WICBitmapInterpolationModeFant,
                )
                .ok()?;
            let conv = f.CreateFormatConverter().ok()?;
            conv.Initialize(
                &scaler.cast::<IWICBitmapSource>().ok()?,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
            let mut bgra = vec![0u8; tw as usize * th as usize * 4];
            conv.CopyPixels(null(), tw * 4, &mut bgra).ok()?;
            let full = Frame { w: tw as usize, h: th as usize, bgra };
            let (cw, ch) = (w.min(full.w), h.min(full.h));
            let (x, y) = ((full.w - cw) / 2, (full.h - ch) / 2);
            let mut out = Vec::with_capacity(cw * ch * 4);
            for row in 0..ch {
                let from = ((y + row) * full.w + x) * 4;
                out.extend_from_slice(&full.bgra[from..from + cw * 4]);
            }
            Some(Frame { w: cw, h: ch, bgra: out })
        })();
        if owned {
            CoUninitialize();
        }
        out
    }
}

unsafe fn reg_string(subkey: PCWSTR, name: PCWSTR) -> Option<String> {
    let mut size = 0u32;
    if RegGetValueW(HKEY_CURRENT_USER, subkey, name, RRF_RT_REG_SZ, None, None, Some(&mut size)).0
        != 0
        || size < 2
    {
        return None;
    }
    let mut buf = vec![0u16; (size / 2) as usize + 1];
    if RegGetValueW(
        HKEY_CURRENT_USER,
        subkey,
        name,
        RRF_RT_REG_SZ,
        None,
        Some(buf.as_mut_ptr().cast()),
        Some(&mut size),
    )
    .0 != 0
    {
        return None;
    }
    let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}
