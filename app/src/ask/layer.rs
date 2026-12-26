//! A Slint platform for the one question window, as a Wayland layer surface:
//! above the other windows without taking the keyboard. Only for compositors
//! with `zwlr_layer_shell_v1` (Sway, Hyprland, KDE and others); everywhere
//! else [`start`] says no and winit is used as before.
//!
//! The keyboard is never asked for while a question is on screen. To unlock,
//! the person clicks into the window first; see [`interactivity`].

use sctk::compositor::{CompositorHandler, CompositorState};
use sctk::output::{OutputHandler, OutputState};
use sctk::reexports::calloop::{EventLoop, LoopHandle, channel};
use sctk::reexports::calloop_wayland_source::WaylandSource;
use sctk::reexports::client::globals::registry_queue_init;
use sctk::reexports::client::protocol::{
    wl_keyboard::WlKeyboard, wl_output, wl_pointer::WlPointer, wl_seat::WlSeat, wl_shm,
    wl_surface::WlSurface, wl_touch::WlTouch,
};
use sctk::reexports::client::{Connection, Dispatch, Proxy, QueueHandle};
use sctk::reexports::protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
    wp_fractional_scale_v1::{self, WpFractionalScaleV1},
};
use sctk::reexports::protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};
use sctk::registry::{ProvidesRegistryState, RegistryState};
use sctk::seat::keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers};
use sctk::seat::pointer::{
    CursorIcon, PointerData, PointerEvent, PointerEventKind, PointerHandler, ThemeSpec,
    ThemedPointer,
};
use sctk::seat::touch::TouchHandler;
use sctk::seat::{Capability, SeatHandler, SeatState};
use sctk::shell::WaylandSurface;
use sctk::shell::wlr_layer::{
    KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
    LayerSurfaceConfigure,
};
use sctk::shm::slot::SlotPool;
use sctk::shm::{Shm, ShmHandler};
use slint::platform::software_renderer::{
    PremultipliedRgbaColor, RepaintBufferType, SoftwareRenderer, TargetPixel,
};
use slint::platform::{
    EventLoopProxy, Key, Platform, PlatformError, PointerEventButton, WindowAdapter, WindowEvent,
};
use slint::{LogicalPosition, LogicalSize, PhysicalSize, SharedString};
use smithay_client_toolkit as sctk;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// The size of the window, as `ask.slint` has it.
const WIDTH: u32 = 460;
const HEIGHT: u32 = 560;

/// Set to `window` to get an ordinary window, as on other desktops: for a
/// screen reader, which cannot read this one.
const OVERRIDE: &str = "AGENTKEYS_POPUP";

/// How far a finger moves before it scrolls instead of pressing.
const SLOP: f64 = 8.0;

/// What the screen, the toolkit and the event loop tell each other.
#[derive(Default)]
struct Shared {
    visible: Cell<bool>,
    redraw: Cell<bool>,
    /// The question on screen takes typed text (the password).
    typing: Cell<bool>,
    /// The person pressed into the window since `typing` began.
    clicked: Cell<bool>,
    cursor: Cell<Option<CursorIcon>>,
    /// Told what the screen has to know.
    notes: RefCell<Option<Notes>>,
    clipboard: RefCell<Option<smithay_clipboard::Clipboard>>,
}

/// What the screen is told, from the event loop.
pub(crate) enum Note {
    /// A new window has been drawn on screen.
    Shown,
    /// The window is this high.
    Height(f32),
    /// The keyboard came.
    Keyboard,
}

type Notes = Box<dyn Fn(Note)>;

/// The pointer, as far as its cursor is concerned.
#[derive(Clone, Copy, PartialEq)]
enum PointerHover {
    Outside,
    /// Over the surface, no cursor set yet.
    InsideUnset,
    /// Over the surface, with this cursor set.
    Inside(CursorIcon),
}

/// How far the drawing of a surface has come.
#[derive(Clone, Copy, PartialEq)]
enum DrawState {
    NotDrawn,
    Drawn,
    /// The screen was told that it is shown.
    ShownNotified,
}

impl Shared {
    fn tell(&self, note: Note) {
        if let Some(f) = self.notes.borrow().as_ref() {
            f(note);
        }
    }
}

thread_local! {
    static SHARED: Rc<Shared> = Rc::default();
}

fn shared() -> Rc<Shared> {
    SHARED.with(Rc::clone)
}

/// Whether the question on screen takes typed text. Saying no gives the
/// keyboard back.
pub(crate) fn typing(allowed: bool) {
    let shared = shared();
    if !allowed {
        shared.clicked.set(false);
    }
    shared.typing.set(allowed);
}

/// Another window is to get the keyboard.
pub(crate) fn release_keyboard() {
    shared().clicked.set(false);
}

/// `f` is told of each [`Note`].
pub(crate) fn on_note(f: impl Fn(Note) + 'static) {
    *shared().notes.borrow_mut() = Some(Box::new(f));
}

/// What the compositor is asked for. Nothing until the person pressed into a
/// window that takes text: a key meant for another program never arrives.
/// Then `Exclusive`, until the question changes, Esc or the close button.
/// `OnDemand` would be kinder but cannot be relied on: it takes a second press
/// to get the keyboard (the password would be typed elsewhere in between),
/// Sway 1.10 drops the keyboard on a change to it, and Sway 1.7 treats it as
/// `Exclusive`.
fn interactivity(typing: bool, clicked: bool) -> KeyboardInteractivity {
    if typing && clicked {
        KeyboardInteractivity::Exclusive
    } else {
        KeyboardInteractivity::None
    }
}

/// The height on a screen this high: a low screen at a large scale gets a
/// lower window, and the text scrolls.
#[expect(
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    reason = "clamped to 440..560"
)]
fn height_for(screen: i32) -> u32 {
    (screen - 100).clamp(440, HEIGHT as i32) as u32
}

/// Where a notch of the wheel or a stroke of a finger takes the content.
/// Wayland counts down as positive, Slint up.
#[expect(clippy::cast_possible_truncation, reason = "Slint takes f32 pixels")]
fn scroll(absolute: f64, discrete: i32, value120: i32) -> f32 {
    // As winit does it on the other path: 60 pixels a notch.
    let notches = if value120 != 0 {
        f64::from(value120) / 120.0
    } else {
        f64::from(discrete)
    };
    if value120 != 0 || discrete != 0 {
        (-notches * 60.0) as f32
    } else {
        -absolute as f32
    }
}

/// What Slint is told for a key; `None`: nothing.
fn key_text(event: &KeyEvent, control: bool) -> Option<SharedString> {
    let named = match event.keysym {
        Keysym::Return | Keysym::KP_Enter => Key::Return,
        Keysym::BackSpace => Key::Backspace,
        Keysym::Tab => Key::Tab,
        Keysym::ISO_Left_Tab => Key::Backtab,
        Keysym::Escape => Key::Escape,
        Keysym::Delete | Keysym::KP_Delete => Key::Delete,
        Keysym::Up | Keysym::KP_Up => Key::UpArrow,
        Keysym::Down | Keysym::KP_Down => Key::DownArrow,
        Keysym::Left | Keysym::KP_Left => Key::LeftArrow,
        Keysym::Right | Keysym::KP_Right => Key::RightArrow,
        Keysym::Home | Keysym::KP_Home => Key::Home,
        Keysym::End | Keysym::KP_End => Key::End,
        Keysym::Page_Up | Keysym::KP_Page_Up => Key::PageUp,
        Keysym::Page_Down | Keysym::KP_Page_Down => Key::PageDown,
        Keysym::Shift_L => Key::Shift,
        Keysym::Shift_R => Key::ShiftR,
        Keysym::Control_L => Key::Control,
        Keysym::Control_R => Key::ControlR,
        Keysym::Alt_L | Keysym::Alt_R | Keysym::Meta_L | Keysym::Meta_R => Key::Alt,
        Keysym::ISO_Level3_Shift | Keysym::Mode_switch => Key::AltGr,
        Keysym::Super_L => Key::Meta,
        Keysym::Super_R => Key::MetaR,
        sym => {
            // With Control held, Slint wants the letter, not the control code.
            let text = if control {
                sym.key_char()?.to_string()
            } else {
                event.utf8.clone()?
            };
            return (!text.is_empty() && !text.starts_with(char::is_control)).then(|| text.into());
        }
    };
    Some(named.into())
}

/// Make this the platform of Slint, if the session is Wayland with a layer
/// shell. `false`: nothing was done and nothing was shown.
pub(crate) fn start() -> bool {
    if std::env::var_os(OVERRIDE).is_some_and(|v| v == "window")
        || std::env::var_os("WAYLAND_DISPLAY").is_none_or(|v| v.is_empty())
    {
        return false;
    }
    match connect() {
        Ok(platform) => slint::platform::set_platform(Box::new(platform)).is_ok(),
        Err(why) => {
            tracing::debug!("no layer shell: {why}");
            false
        }
    }
}

enum Message {
    Run(Box<dyn FnOnce() + Send>),
    Quit,
}

/// Bind everything, and make one surface without showing it to see that the
/// compositor answers. Any error here still leaves winit to try.
fn connect() -> Result<LayerPlatform, Box<dyn std::error::Error>> {
    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
    let qh = queue.handle();
    let compositor = CompositorState::bind(&globals, &qh)?;
    let layer_shell = LayerShell::bind(&globals, &qh)?;
    let shm = Shm::bind(&globals, &qh)?;
    let fractional = globals
        .bind::<WpFractionalScaleManagerV1, _, _>(&qh, 1..=1, ())
        .ok()
        .zip(globals.bind::<WpViewporter, _, _>(&qh, 1..=1, ()).ok());
    let pool = SlotPool::new((WIDTH * HEIGHT * 4) as usize, &shm)?;
    let event_loop: EventLoop<'static, State> = EventLoop::try_new()?;
    let mut state = State {
        conn: conn.clone(),
        qh: qh.clone(),
        loops: event_loop.handle(),
        registry: RegistryState::new(&globals),
        seats: SeatState::new(&globals, &qh),
        outputs: OutputState::new(&globals, &qh),
        compositor,
        layer_shell,
        shm,
        pool,
        fractional,
        shared: shared(),
        adapter: None,
        surface: None,
        pointer: None,
        keyboard: None,
        touch: None,
        over: PointerHover::Outside,
        focused: false,
        control: false,
        down: Vec::new(),
        finger: None,
        quit: false,
    };
    queue.roundtrip(&mut state)?;

    state.open();
    for _ in 0..10 {
        queue.roundtrip(&mut state)?;
        if state.surface.as_ref().is_some_and(|s| s.configured) {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    if !state.surface.take().is_some_and(|s| s.configured) {
        return Err("the compositor did not answer".into());
    }

    WaylandSource::new(conn, queue).insert(event_loop.handle())?;
    let (send, receive) = channel::channel();
    event_loop
        .handle()
        .insert_source(receive, |event, (), state: &mut State| match event {
            channel::Event::Msg(Message::Run(f)) => f(),
            channel::Event::Msg(Message::Quit) => state.quit = true,
            channel::Event::Closed => {}
        })?;
    Ok(LayerPlatform {
        start: Instant::now(),
        proxy: Sender(send),
        run: RefCell::new(Some((event_loop, state))),
    })
}

struct LayerPlatform {
    start: Instant,
    proxy: Sender,
    run: RefCell<Option<(EventLoop<'static, State>, State)>>,
}

#[derive(Clone)]
struct Sender(channel::Sender<Message>);

impl Sender {
    fn put(&self, message: Message) -> Result<(), slint::EventLoopError> {
        self.0
            .send(message)
            .map_err(|_| slint::EventLoopError::EventLoopTerminated)
    }
}

impl EventLoopProxy for Sender {
    fn quit_event_loop(&self) -> Result<(), slint::EventLoopError> {
        self.put(Message::Quit)
    }

    fn invoke_from_event_loop(
        &self,
        event: Box<dyn FnOnce() + Send>,
    ) -> Result<(), slint::EventLoopError> {
        self.put(Message::Run(event))
    }
}

impl Platform for LayerPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        let mut run = self.run.borrow_mut();
        let Some((_, state)) = run.as_mut() else {
            return Err("the event loop runs already".into());
        };
        let adapter = Adapter::new(state.shared.clone());
        state.adapter = Some(adapter.clone());
        Ok(adapter)
    }

    fn duration_since_start(&self) -> Duration {
        self.start.elapsed()
    }

    fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
        Some(Box::new(self.proxy.clone()))
    }

    fn clipboard_text(&self, clipboard: slint::platform::Clipboard) -> Option<String> {
        if clipboard != slint::platform::Clipboard::DefaultClipboard {
            return None;
        }
        shared().clipboard.borrow().as_ref()?.load().ok()
    }

    fn run_event_loop(&self) -> Result<(), PlatformError> {
        let (mut event_loop, mut state) = self
            .run
            .borrow_mut()
            .take()
            .ok_or("the event loop runs already")?;
        while !state.quit {
            slint::platform::update_timers_and_animations();
            state.sync();
            let mut wait = slint::platform::duration_until_next_timer_update();
            // An animation is drawn as fast as the compositor takes frames.
            if state.idle_animation() {
                wait = Some(Duration::from_millis(16));
            }
            // The compositor going away ends the program; the core starts it
            // again when there is a question.
            event_loop
                .dispatch(wait, &mut state)
                .map_err(|e| PlatformError::Other(e.to_string()))?;
        }
        Ok(())
    }
}

/// What Slint sees of the window.
struct Adapter {
    window: slint::Window,
    renderer: SoftwareRenderer,
    size: Cell<PhysicalSize>,
    shared: Rc<Shared>,
}

impl Adapter {
    fn new(shared: Rc<Shared>) -> Rc<Self> {
        Rc::new_cyclic(|weak: &std::rc::Weak<Self>| Self {
            window: slint::Window::new(weak.clone()),
            renderer: SoftwareRenderer::new_with_repaint_buffer_type(RepaintBufferType::NewBuffer),
            size: Cell::new(PhysicalSize::new(WIDTH, HEIGHT)),
            shared,
        })
    }

    fn event(&self, event: WindowEvent) {
        // An error here is a bug in a screen; nothing to do about it.
        let _ = self.window.dispatch_event_with_result(event);
    }
}

impl WindowAdapter for Adapter {
    fn window(&self) -> &slint::Window {
        &self.window
    }

    fn size(&self) -> PhysicalSize {
        self.size.get()
    }

    fn renderer(&self) -> &dyn slint::platform::Renderer {
        &self.renderer
    }

    fn set_visible(&self, visible: bool) -> Result<(), PlatformError> {
        self.shared.visible.set(visible);
        self.shared.redraw.set(visible);
        Ok(())
    }

    fn request_redraw(&self) {
        self.shared.redraw.set(true);
    }

    fn internal(
        &self,
        _: i_slint_core::InternalToken,
    ) -> Option<&dyn i_slint_core::window::WindowAdapterInternal> {
        Some(self)
    }
}

/// The hand over a link and the bar over a field.
impl i_slint_core::window::WindowAdapterInternal for Adapter {
    fn set_mouse_cursor(
        &self,
        cursor: i_slint_core::cursor::MouseCursorInner,
    ) -> i_slint_core::cursor::MouseCursorHandling {
        use i_slint_core::cursor::MouseCursorInner::BuiltIn;
        use i_slint_core::items::BuiltInMouseCursor as C;
        self.shared.cursor.set(Some(match cursor {
            BuiltIn(C::Pointer) => CursorIcon::Pointer,
            BuiltIn(C::Text) => CursorIcon::Text,
            _ => CursorIcon::Default,
        }));
        i_slint_core::cursor::MouseCursorHandling::Platform
    }
}

/// One pixel of `wl_shm`'s `Xrgb8888`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Xrgb {
    b: u8,
    g: u8,
    r: u8,
    x: u8,
}

impl TargetPixel for Xrgb {
    #[expect(clippy::cast_possible_truncation, reason = "at most 255")]
    fn blend(&mut self, color: PremultipliedRgbaColor) {
        let rest = u16::from(u8::MAX - color.alpha);
        let mix = |under: u8, over: u8| (u16::from(under) * rest / 255) as u8 + over;
        self.r = mix(self.r, color.red);
        self.g = mix(self.g, color.green);
        self.b = mix(self.b, color.blue);
    }

    fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Self { b, g, r, x: 255 }
    }
}

/// The surface on screen.
struct Surface {
    layer: LayerSurface,
    fraction: Option<(WpFractionalScaleV1, WpViewport)>,
    /// The screen it is on, once the compositor has said.
    output: Option<wl_output::WlOutput>,
    /// In the compositor's units.
    height: u32,
    scale: f32,
    configured: bool,
    /// A frame is with the compositor: no new one until it asks.
    pending: bool,
    draw_state: DrawState,
    interactivity: KeyboardInteractivity,
}

impl Drop for Surface {
    fn drop(&mut self) {
        if let Some((fraction, viewport)) = &self.fraction {
            fraction.destroy();
            viewport.destroy();
        }
    }
}

/// A finger on the surface.
#[derive(Clone, Copy)]
struct Finger {
    id: i32,
    start: (f64, f64),
    last: (f64, f64),
    /// It moved, so it scrolls and presses nothing.
    scrolls: bool,
}

struct State {
    conn: Connection,
    qh: QueueHandle<Self>,
    loops: LoopHandle<'static, Self>,
    registry: RegistryState,
    seats: SeatState,
    outputs: OutputState,
    compositor: CompositorState,
    layer_shell: LayerShell,
    shm: Shm,
    pool: SlotPool,
    fractional: Option<(WpFractionalScaleManagerV1, WpViewporter)>,
    shared: Rc<Shared>,
    adapter: Option<Rc<Adapter>>,
    surface: Option<Surface>,
    pointer: Option<ThemedPointer>,
    keyboard: Option<WlKeyboard>,
    touch: Option<WlTouch>,
    over: PointerHover,
    /// The surface has the keyboard.
    focused: bool,
    control: bool,
    /// The keys told as pressed, to release exactly those.
    down: Vec<(u32, SharedString)>,
    /// The one finger that counts.
    finger: Option<Finger>,
    quit: bool,
}

impl State {
    /// A new surface, on the screen the compositor picks (the focused one).
    fn open(&mut self) {
        let wl = self.compositor.create_surface(&self.qh);
        let fraction = self.fractional.as_ref().map(|(scales, viewports)| {
            (
                scales.get_fractional_scale(&wl, &self.qh, ()),
                viewports.get_viewport(&wl, &self.qh, ()),
            )
        });
        let layer = self.layer_shell.create_layer_surface(
            &self.qh,
            wl,
            Layer::Overlay,
            Some("agentkeys"),
            None,
        );
        // No anchor: centred. No exclusive zone: nothing moves for it.
        layer.set_size(WIDTH, HEIGHT);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        layer.commit();
        self.surface = Some(Surface {
            layer,
            fraction,
            output: None,
            height: HEIGHT,
            scale: 1.0,
            configured: false,
            pending: false,
            draw_state: DrawState::NotDrawn,
            interactivity: KeyboardInteractivity::None,
        });
    }

    fn close(&mut self) {
        self.surface = None;
        self.over = PointerHover::Outside;
        self.finger = None;
        self.shared.clicked.set(false);
        self.unfocus();
    }

    /// Bring the screen up to what was asked for.
    fn sync(&mut self) {
        if !self.shared.visible.get() {
            if self.surface.is_some() {
                self.close();
            }
            return;
        }
        if self.surface.is_none() {
            self.shared.redraw.set(true);
            self.open();
        }
        if let Some(s) = &mut self.surface {
            let want = interactivity(self.shared.typing.get(), self.shared.clicked.get());
            if s.configured && want != s.interactivity {
                s.interactivity = want;
                s.layer.set_keyboard_interactivity(want);
                s.layer.commit();
            }
        }
        if self.over != PointerHover::Outside {
            let want = self.shared.cursor.get().unwrap_or(CursorIcon::Default);
            if self.over != PointerHover::Inside(want)
                && let Some(pointer) = &self.pointer
                && pointer.set_cursor(&self.conn, want).is_ok()
            {
                self.over = PointerHover::Inside(want);
            }
        }
        self.draw();
    }

    fn idle_animation(&self) -> bool {
        self.surface
            .as_ref()
            .is_some_and(|s| s.configured && !s.pending)
            && self
                .adapter
                .as_ref()
                .is_some_and(|a| a.window.has_active_animations())
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        reason = "Wayland takes i32 sizes of a small window"
    )]
    fn draw(&mut self) {
        let (Some(s), Some(adapter)) = (&mut self.surface, &self.adapter) else {
            return;
        };
        if !s.configured
            || s.pending
            || !(self.shared.redraw.replace(false) || adapter.window.has_active_animations())
        {
            return;
        }
        let size = adapter.size.get();
        let (w, h) = (size.width as i32, size.height as i32);
        let Ok((buffer, bytes)) = self
            .pool
            .create_buffer(w, h, w * 4, wl_shm::Format::Xrgb8888)
        else {
            self.quit = true;
            return;
        };
        // SAFETY: `Xrgb` is four bytes without alignment or invalid values,
        // and `bytes` holds `w * h` of them.
        let pixels = unsafe {
            std::slice::from_raw_parts_mut(bytes.as_mut_ptr().cast::<Xrgb>(), bytes.len() / 4)
        };
        adapter.renderer.render(pixels, size.width as usize);
        let wl = s.layer.wl_surface();
        match &s.fraction {
            Some((_, viewport)) => viewport.set_destination(WIDTH as i32, s.height as i32),
            None => wl.set_buffer_scale(s.scale as i32),
        }
        wl.frame(&self.qh, wl.clone());
        if buffer.attach_to(wl).is_err() {
            return;
        }
        wl.damage_buffer(0, 0, w, h);
        wl.commit();
        s.pending = true;
        if s.draw_state == DrawState::NotDrawn {
            s.draw_state = DrawState::Drawn;
        }
    }

    /// Tell Slint the size in pixels, after the size or the scale changed.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "a small window at a positive scale"
    )]
    fn resize(&mut self) {
        let (Some(s), Some(adapter)) = (&self.surface, &self.adapter) else {
            return;
        };
        adapter.size.set(PhysicalSize::new(
            (WIDTH as f32 * s.scale).round() as u32,
            (s.height as f32 * s.scale).round() as u32,
        ));
        adapter.event(WindowEvent::ScaleFactorChanged {
            scale_factor: s.scale,
        });
        self.shared.tell(Note::Height(s.height as f32));
        adapter.event(WindowEvent::Resized {
            size: LogicalSize::new(WIDTH as f32, s.height as f32),
        });
        self.shared.redraw.set(true);
    }

    fn mine(&self, surface: &WlSurface) -> bool {
        self.surface
            .as_ref()
            .is_some_and(|s| s.layer.wl_surface() == surface)
    }

    fn set_scale(&mut self, scale: f32) {
        if let Some(s) = &mut self.surface
            && s.scale.to_bits() != scale.to_bits()
        {
            s.scale = scale;
            self.resize();
        }
    }

    fn send(&self, event: WindowEvent) {
        if let Some(adapter) = &self.adapter {
            adapter.event(event);
        }
    }

    /// The person pressed into the window: now it may ask for the keyboard,
    /// if there is something to type.
    fn pressed(&mut self) {
        if !self.shared.typing.get() {
            return;
        }
        // Made before the keyboard comes, or the compositor would not tell it
        // what is on the clipboard.
        self.shared.clipboard.borrow_mut().get_or_insert_with(|| {
            // SAFETY: the connection lives as long as the program.
            unsafe { smithay_clipboard::Clipboard::new(self.conn.backend().display_ptr().cast()) }
        });
        self.shared.clicked.set(true);
    }

    fn key(&mut self, event: &KeyEvent, repeated: bool) {
        // Only for a field the person pressed into.
        if !(self.focused && self.shared.clicked.get()) {
            return;
        }
        let Some(text) = key_text(event, self.control) else {
            return;
        };
        if repeated {
            return self.send(WindowEvent::KeyPressRepeated { text });
        }
        if text == SharedString::from(Key::Escape) {
            // Gives the keyboard back.
            self.shared.clicked.set(false);
        }
        self.down.retain(|d| d.0 != event.raw_code);
        self.down.push((event.raw_code, text.clone()));
        self.send(WindowEvent::KeyPressed { text });
    }

    fn focus(&mut self) {
        if !std::mem::replace(&mut self.focused, true) {
            self.send(WindowEvent::WindowActiveChanged(true));
            self.shared.tell(Note::Keyboard);
            if self.control {
                self.send(WindowEvent::KeyPressed {
                    text: Key::Control.into(),
                });
            }
        }
    }

    /// The keyboard is gone: nothing stays held.
    fn unfocus(&mut self) {
        if !std::mem::take(&mut self.focused) {
            return;
        }
        self.control = false;
        for (_, text) in std::mem::take(&mut self.down) {
            self.send(WindowEvent::KeyReleased { text });
        }
        self.send(WindowEvent::WindowActiveChanged(false));
    }
}

impl LayerShellHandler for State {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        // Its screen is gone; the next round makes one on another. Without
        // any screen, end: the core starts the program again.
        self.close();
        self.quit |= self.outputs.outputs().next().is_none();
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        _: LayerSurfaceConfigure,
        _: u32,
    ) {
        if let Some(s) = &mut self.surface
            && &s.layer == layer
        {
            // The size asked for is kept: without an anchor it is ours.
            s.configured = true;
            self.resize();
        }
    }
}

impl CompositorHandler for State {
    #[expect(clippy::cast_precision_loss, reason = "a small whole scale")]
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &WlSurface,
        factor: i32,
    ) {
        // Whole steps, for a compositor without fractional scales.
        if self.fractional.is_none() && self.mine(surface) {
            self.set_scale(factor.max(1) as f32);
        }
    }

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, surface: &WlSurface, _: u32) {
        if !self.mine(surface) {
            return;
        }
        let Some(s) = &mut self.surface else { return };
        s.pending = false;
        if s.draw_state == DrawState::Drawn {
            s.draw_state = DrawState::ShownNotified;
            self.shared.tell(Note::Shown);
        }
    }

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &WlSurface,
        output: &wl_output::WlOutput,
    ) {
        if !self.mine(surface) {
            return;
        }
        if let Some(s) = &mut self.surface {
            s.output = Some(output.clone());
        }
        let Some((_, screen)) = self.outputs.info(output).and_then(|i| i.logical_size) else {
            return;
        };
        if let Some(s) = &mut self.surface
            && s.height != height_for(screen)
        {
            s.height = height_for(screen);
            s.layer.set_size(WIDTH, s.height);
            s.layer.commit();
            self.resize();
        }
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: wl_output::Transform,
    ) {
    }
}

impl Dispatch<WpFractionalScaleV1, ()> for State {
    #[expect(
        clippy::cast_precision_loss,
        reason = "scales are small numbers of 120ths"
    )]
    fn event(
        state: &mut Self,
        proxy: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event
            && state
                .surface
                .as_ref()
                .is_some_and(|s| s.fraction.as_ref().is_some_and(|f| &f.0 == proxy))
        {
            state.set_scale(scale as f32 / 120.0);
        }
    }
}

impl SeatHandler for State {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: WlSeat,
        capability: Capability,
    ) {
        match capability {
            Capability::Pointer if self.pointer.is_none() => {
                let cursor = self.compositor.create_surface(qh);
                let shm = self.shm.wl_shm();
                let theme = ThemeSpec::default();
                self.pointer = self
                    .seats
                    .get_pointer_with_theme(qh, &seat, shm, cursor, theme)
                    .ok();
            }
            Capability::Keyboard if self.keyboard.is_none() => {
                self.keyboard = self
                    .seats
                    .get_keyboard_with_repeat(
                        qh,
                        &seat,
                        None,
                        self.loops.clone(),
                        Box::new(|state: &mut Self, _, event| state.key(&event, true)),
                    )
                    .ok();
            }
            Capability::Touch if self.touch.is_none() => {
                self.touch = self.seats.get_touch(qh, &seat).ok();
            }
            _ => {}
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: WlSeat,
        capability: Capability,
    ) {
        match capability {
            Capability::Pointer => (self.pointer, self.over) = (None, PointerHover::Outside),
            Capability::Keyboard => {
                if let Some(k) = self.keyboard.take()
                    && k.version() >= 3
                {
                    k.release();
                }
                self.unfocus();
            }
            Capability::Touch => (self.touch, self.finger) = (None, None),
            _ => {}
        }
    }
}

impl KeyboardHandler for State {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        surface: &WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
        // Keys held on arrival are not passed on.
        if self.mine(surface) {
            self.focus();
        }
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: &WlSurface,
        _: u32,
    ) {
        self.unfocus();
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        // A key arrives only with the focus. The toolkit leaves out an
        // `enter` that comes before the keymap.
        self.focus();
        self.key(&event, false);
    }

    fn repeat_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        self.key(&event, true);
    }

    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        if let Some(at) = self.down.iter().position(|d| d.0 == event.raw_code) {
            let (_, text) = self.down.swap_remove(at);
            self.send(WindowEvent::KeyReleased { text });
        }
    }

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        modifiers: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
        if std::mem::replace(&mut self.control, modifiers.ctrl) == modifiers.ctrl
            || !(self.focused && self.shared.clicked.get())
        {
            return;
        }
        // Slint goes by the key, which a keyboard need not send (sticky
        // keys, a virtual keyboard).
        let text = Key::Control.into();
        self.send(if modifiers.ctrl {
            WindowEvent::KeyPressed { text }
        } else {
            WindowEvent::KeyReleased { text }
        });
    }
}

#[expect(clippy::cast_possible_truncation, reason = "Slint takes f32 positions")]
fn at(position: (f64, f64)) -> LogicalPosition {
    LogicalPosition::new(position.0 as f32, position.1 as f32)
}

impl PointerHandler for State {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            if !self.mine(&event.surface) {
                continue;
            }
            let position = at(event.position);
            let button = |code| match code {
                0x110 => PointerEventButton::Left,
                0x111 => PointerEventButton::Right,
                0x112 => PointerEventButton::Middle,
                _ => PointerEventButton::Other,
            };
            match event.kind {
                PointerEventKind::Enter { .. } => {
                    self.over = PointerHover::InsideUnset;
                    self.send(WindowEvent::PointerMoved { position });
                }
                PointerEventKind::Leave { .. } => {
                    self.over = PointerHover::Outside;
                    self.send(WindowEvent::PointerExited);
                }
                PointerEventKind::Motion { .. } => {
                    self.send(WindowEvent::PointerMoved { position });
                }
                PointerEventKind::Press { button: code, .. } => {
                    self.pressed();
                    self.send(WindowEvent::PointerPressed {
                        position,
                        button: button(code),
                    });
                }
                PointerEventKind::Release { button: code, .. } => {
                    self.send(WindowEvent::PointerReleased {
                        position,
                        button: button(code),
                    });
                }
                PointerEventKind::Axis {
                    horizontal: h,
                    vertical: v,
                    ..
                } => self.send(WindowEvent::PointerScrolled {
                    position,
                    delta_x: scroll(h.absolute, h.discrete, h.value120),
                    delta_y: scroll(v.absolute, v.discrete, v.value120),
                }),
            }
        }
    }
}

/// A tap presses; a finger that moves scrolls and presses nothing.
impl TouchHandler for State {
    fn down(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlTouch,
        _: u32,
        _: u32,
        surface: WlSurface,
        id: i32,
        position: (f64, f64),
    ) {
        if self.finger.is_some() || !self.mine(&surface) {
            return;
        }
        self.finger = Some(Finger {
            id,
            start: position,
            last: position,
            scrolls: false,
        });
        self.pressed();
        let position = at(position);
        self.send(WindowEvent::PointerMoved { position });
        self.send(WindowEvent::PointerPressed {
            position,
            button: PointerEventButton::Left,
        });
    }

    #[expect(clippy::cast_possible_truncation, reason = "Slint takes f32 pixels")]
    fn motion(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlTouch,
        _: u32,
        id: i32,
        position: (f64, f64),
    ) {
        let Some(finger) = self.finger.as_mut().filter(|f| f.id == id) else {
            return;
        };
        let (dx, dy) = (position.0 - finger.last.0, position.1 - finger.last.1);
        finger.last = position;
        let from = (position.0 - finger.start.0).hypot(position.1 - finger.start.1);
        let began = !finger.scrolls && from > SLOP;
        finger.scrolls |= began;
        if !finger.scrolls {
            return;
        }
        if began {
            // Away from what was pressed, so that lifting presses nothing.
            self.send(WindowEvent::PointerExited);
        }
        self.send(WindowEvent::PointerScrolled {
            position: at(position),
            delta_x: dx as f32,
            delta_y: dy as f32,
        });
    }

    fn up(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlTouch, _: u32, _: u32, id: i32) {
        let Some(finger) = self.finger.filter(|f| f.id == id) else {
            return;
        };
        self.finger = None;
        if !finger.scrolls {
            self.send(WindowEvent::PointerReleased {
                position: at(finger.last),
                button: PointerEventButton::Left,
            });
        }
        self.send(WindowEvent::PointerExited);
    }

    fn cancel(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlTouch) {
        self.finger = None;
        self.send(WindowEvent::PointerExited);
    }

    fn shape(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlTouch,
        _: i32,
        _: f64,
        _: f64,
    ) {
    }
    fn orientation(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlTouch, _: i32, _: f64) {}
}

impl OutputHandler for State {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    /// Sway from 1.9 does not close a layer surface whose screen goes: make
    /// it anew on another.
    fn output_destroyed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        if self
            .surface
            .as_ref()
            .is_some_and(|s| s.output.as_ref() == Some(&output))
        {
            self.close();
        }
    }
}

impl ShmHandler for State {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for State {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    sctk::registry_handlers![OutputState, SeatState];
}

sctk::delegate_compositor!(State);
sctk::delegate_output!(State);
sctk::delegate_shm!(State);
sctk::delegate_layer!(State);
sctk::delegate_registry!(State);
sctk::delegate_seat!(State);
sctk::delegate_keyboard!(State);
sctk::delegate_pointer!(State, pointer: [PointerData]);
sctk::delegate_touch!(State);
sctk::reexports::client::delegate_noop!(State: ignore WpFractionalScaleManagerV1);
sctk::reexports::client::delegate_noop!(State: ignore WpViewporter);
sctk::reexports::client::delegate_noop!(State: ignore WpViewport);

#[cfg(test)]
mod tests {
    use super::*;
    use KeyboardInteractivity::Exclusive;

    #[test]
    fn the_keyboard_is_asked_for_only_after_a_click_into_a_field() {
        let none = KeyboardInteractivity::None;
        assert_eq!(interactivity(false, false), none);
        assert_eq!(interactivity(false, true), none);
        assert_eq!(interactivity(true, false), none);
        assert_eq!(interactivity(true, true), Exclusive);
    }

    #[test]
    fn saying_no_typing_forgets_the_click() {
        typing(true);
        shared().clicked.set(true);
        typing(true);
        assert!(shared().clicked.get());
        typing(false);
        assert!(!shared().clicked.get());
    }

    #[test]
    fn a_low_screen_gets_a_lower_window() {
        assert_eq!(height_for(1080), 560);
        assert_eq!(height_for(600), 500);
        assert_eq!(height_for(360), 440);
    }

    #[test]
    fn the_wheel_and_the_touchpad_scroll() {
        // A notch down moves the content up.
        assert_eq!(scroll(15.0, 0, 120), -60.0);
        assert_eq!(scroll(-15.0, -1, 0), 60.0);
        // A touchpad goes by its pixels.
        assert_eq!(scroll(7.5, 0, 0), -7.5);
        assert_eq!(scroll(0.0, 0, 0), 0.0);
    }

    #[test]
    fn keys_become_text() {
        let text = |keysym, utf8: Option<&str>, control| {
            let event = KeyEvent {
                time: 0,
                raw_code: 0,
                keysym,
                utf8: utf8.map(str::to_owned),
            };
            key_text(&event, control).map(String::from)
        };
        assert_eq!(text(Keysym::a, Some("a"), false), Some("a".into()));
        // Composed from a dead key.
        assert_eq!(text(Keysym::e, Some("é"), false), Some("é".into()));
        // A dead key alone.
        assert_eq!(text(Keysym::dead_acute, None, false), None);
        assert_eq!(text(Keysym::v, Some("\u{16}"), true), Some("v".into()));
        assert_eq!(
            text(Keysym::Return, Some("\r"), false),
            Some(SharedString::from(Key::Return).into())
        );
    }

    #[test]
    fn pixels_blend_over_the_background() {
        let mut p = Xrgb::from_rgb(200, 100, 0);
        let colour = |red, green, blue, alpha| PremultipliedRgbaColor {
            red,
            green,
            blue,
            alpha,
        };
        p.blend(colour(0, 0, 0, 0));
        assert_eq!((p.r, p.g, p.b), (200, 100, 0));
        p.blend(colour(10, 20, 30, 255));
        assert_eq!((p.r, p.g, p.b), (10, 20, 30));
    }
}
