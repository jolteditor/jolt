//! The shadow around a window on Wayland, where the desktop leaves it to the app and gpui draws none.
//!
//! It is made of surfaces of its own under the window's (`wl_subsurface`), which take no input: clicks there are for what is behind, and
//! the window knows nothing of it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::io::Write as _;
use std::os::fd::AsFd as _;
use std::ptr::NonNull;
use std::rc::Rc;

use crate::shadow_shape::{Part, ShadowLook, parts, pixels};
use anyhow::{Context as _, Result};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use wayland_client::backend::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_region, wl_registry, wl_shm, wl_shm_pool, wl_subcompositor, wl_subsurface, wl_surface,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy as _, QueueHandle, delegate_noop};

/// What handles the events of the shadows' surfaces. Those of buffers say when one isn't needed any more.
struct Events;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Events {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, ()> for Events {
    fn event(_: &mut Self, buffer: &wl_buffer::WlBuffer, event: wl_buffer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_buffer::Event::Release = event {
            buffer.destroy();
        }
    }
}

delegate_noop!(Events: ignore wl_surface::WlSurface);
delegate_noop!(Events: ignore wl_shm::WlShm);
delegate_noop!(Events: wl_compositor::WlCompositor);
delegate_noop!(Events: wl_subcompositor::WlSubcompositor);
delegate_noop!(Events: wl_subsurface::WlSubsurface);
delegate_noop!(Events: wl_shm_pool::WlShmPool);
delegate_noop!(Events: wl_region::WlRegion);

/// What of gpui's connection the shadows need, with events of their own.
struct Compositor {
    connection: Connection,
    events: RefCell<EventQueue<Events>>,
    queue: QueueHandle<Events>,
    surfaces: wl_compositor::WlCompositor,
    subsurfaces: wl_subcompositor::WlSubcompositor,
    memory: wl_shm::WlShm,
}

thread_local! {
    /// By its display; none where one lacks what is needed.
    static COMPOSITORS: RefCell<HashMap<NonNull<c_void>, Option<Rc<Compositor>>>> = RefCell::default();
}

impl Compositor {
    fn of(display: NonNull<c_void>) -> Option<Rc<Self>> {
        COMPOSITORS.with_borrow_mut(|compositors| {
            let compositor = compositors.entry(display).or_insert_with(|| {
                Self::connect(display).inspect_err(|error| log::warn!("No shadows around windows: {error:#}")).ok().map(Rc::new)
            });
            compositor.clone()
        })
    }

    fn connect(display: NonNull<c_void>) -> Result<Self> {
        // SAFETY: it is gpui's connection, which stays until the app ends.
        let connection = Connection::from_backend(unsafe { Backend::from_foreign_display(display.as_ptr().cast()) });
        let (globals, events) = registry_queue_init::<Events>(&connection)?;
        let queue = events.handle();
        Ok(Self {
            surfaces: globals.bind(&queue, 1..=4, ()).context("wl_compositor")?,
            subsurfaces: globals.bind(&queue, 1..=1, ()).context("wl_subcompositor")?,
            memory: globals.bind(&queue, 1..=1, ()).context("wl_shm")?,
            events: RefCell::new(events),
            connection,
            queue,
        })
    }

    /// Buffers with `pixels`, for one part after another.
    fn buffers(&self, parts: &[Part], pixels: &[u8]) -> Result<Vec<wl_buffer::WlBuffer>> {
        let file = rustix::fs::memfd_create("jolt-shadow", rustix::fs::MemfdFlags::CLOEXEC)?;
        let mut file = std::fs::File::from(file);
        file.write_all(pixels)?;
        let pool = self.memory.create_pool(file.as_fd(), pixels.len() as i32, &self.queue, ());
        let mut offset = 0;
        let mut buffer = |part: &Part| {
            let (width, height) = (part.width as i32, part.height as i32);
            let buffer = pool.create_buffer(offset, width, height, width * 4, wl_shm::Format::Argb8888, &self.queue, ());
            offset += width * 4 * height;
            buffer
        };
        let buffers = parts.iter().map(&mut buffer).collect();
        pool.destroy();
        Ok(buffers)
    }
}

/// One of the shadow's surfaces.
struct Piece {
    surface: wl_surface::WlSurface,
    place: wl_subsurface::WlSubsurface,
}

impl Drop for Piece {
    fn drop(&mut self) {
        self.place.destroy();
        self.surface.destroy();
    }
}

/// The shadow of a window. It shows and changes along with what the window shows next.
pub struct WindowShadow {
    compositor: Rc<Compositor>,
    pieces: Vec<Piece>,
    shown: Option<(ShadowLook, usize, usize)>,
}

impl WindowShadow {
    /// None on X11, where the window manager has shadows.
    pub fn new(window: &(impl HasWindowHandle + HasDisplayHandle + ?Sized)) -> Option<Self> {
        let RawDisplayHandle::Wayland(display) = window.display_handle().ok()?.as_raw() else { return None };
        let RawWindowHandle::Wayland(handle) = window.window_handle().ok()?.as_raw() else { return None };
        let compositor = Compositor::of(display.display)?;
        // SAFETY: it is the window's surface, which is there for as long as the window.
        let id = unsafe { ObjectId::from_ptr(wl_surface::WlSurface::interface(), handle.surface.as_ptr().cast()) }.ok()?;
        let parent = wl_surface::WlSurface::from_id(&compositor.connection, id).ok()?;
        let region = compositor.surfaces.create_region(&compositor.queue, ());
        let pieces = (0..4).map(|_| {
            let surface = compositor.surfaces.create_surface(&compositor.queue, ());
            let place = compositor.subsurfaces.get_subsurface(&surface, &parent, &compositor.queue, ());
            place.place_below(&parent);
            surface.set_input_region(Some(&region));
            Piece { surface, place }
        });
        let pieces = pieces.collect();
        region.destroy();
        Some(Self { compositor, pieces, shown: None })
    }

    /// Has it be around a window of that size, or gone. The window has to show something new after it.
    pub fn show(&mut self, look: Option<ShadowLook>, width: usize, height: usize) {
        let wanted = look.filter(|_| width > 0 && height > 0).map(|look| (look, width, height));
        if self.shown == wanted {
            return;
        }
        self.compositor.events.borrow_mut().dispatch_pending(&mut Events).ok();
        let Some((look, ..)) = wanted else {
            for piece in &self.pieces {
                piece.surface.attach(None, 0, 0);
                piece.surface.commit();
            }
            self.shown = None;
            return;
        };
        let parts = parts(look, width, height);
        // A buffer can't be empty.
        let seen = parts.iter().filter(|part| part.width > 0 && part.height > 0).copied().collect::<Vec<_>>();
        let mut buffers = match self.compositor.buffers(&seen, &pixels(look, width, height, &seen)) {
            Ok(buffers) => buffers.into_iter(),
            Err(error) => return log::warn!("No shadow around a window: {error:#}"),
        };
        for (piece, part) in self.pieces.iter().zip(&parts) {
            let buffer = if seen.contains(part) { buffers.next() } else { None };
            piece.place.set_position(part.x, part.y);
            piece.surface.attach(buffer.as_ref(), 0, 0);
            piece.surface.damage(0, 0, i32::MAX, i32::MAX);
            piece.surface.commit();
        }
        self.shown = wanted;
    }
}
