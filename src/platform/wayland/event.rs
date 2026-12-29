//! Smithay event loop integration via calloop.
//!
//! Two retained event sources:
//! 1. `WaylandListenSource` — wraps a duplicate of the `ListeningSocket` fd as
//!    a `Generic<OwnedFd>` source. Fires when a client connects; the loop
//!    callback calls `WaylandDisplay::accept_all_clients()`.
//! 2. `WaylandEventSource` — wraps a duplicate of the `Display` poll fd as a
//!    `Generic<OwnedFd>` source. Fires when client I/O is ready; the loop
//!    callback dispatches client requests and flushes outgoing events.
//!
//! `WaylandRuntime` owns the retained `calloop::EventLoop` together with the
//! display and provides the production loop plus a bounded runner for tests.

use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::time::Duration;

use calloop::generic::Generic;
use calloop::{
    EventLoop, EventSource, Interest, Mode, Poll, PostAction, Readiness, RegistrationToken, Token,
    TokenFactory,
};

use smithay::reexports::wayland_server::{Display, ListeningSocket};

use super::display::WaylandDisplay;

/// Event emitted by the listening socket source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaylandListenEvent {
    /// A new client is connecting — call `accept_all_clients()`.
    NewConnection,
}

/// Retained calloop event source for the `ListeningSocket`.
pub struct WaylandListenSource {
    inner: Generic<OwnedFd, io::Error>,
}

impl WaylandListenSource {
    /// Wrap a `ListeningSocket` as a calloop source (dups the fd).
    pub fn new(socket: &ListeningSocket) -> io::Result<Self> {
        let fd = socket.as_fd().try_clone_to_owned()?;
        Ok(Self {
            inner: Generic::new(fd, Interest::READ, Mode::Level),
        })
    }
}

impl std::fmt::Debug for WaylandListenSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WaylandListenSource").finish_non_exhaustive()
    }
}

impl EventSource for WaylandListenSource {
    type Event = WaylandListenEvent;
    type Metadata = ();
    type Ret = ();
    type Error = io::Error;

    fn process_events<F>(
        &mut self,
        readiness: Readiness,
        token: Token,
        mut callback: F,
    ) -> io::Result<PostAction>
    where
        F: FnMut(Self::Event, &mut Self::Metadata) -> Self::Ret,
    {
        self.inner.process_events(readiness, token, |_ready, _fd| {
            callback(WaylandListenEvent::NewConnection, &mut ());
            Ok(PostAction::Continue)
        })?;
        Ok(PostAction::Continue)
    }

    fn register(
        &mut self,
        poll: &mut Poll,
        token_factory: &mut TokenFactory,
    ) -> calloop::Result<()> {
        self.inner.register(poll, token_factory)
    }

    fn reregister(
        &mut self,
        poll: &mut Poll,
        token_factory: &mut TokenFactory,
    ) -> calloop::Result<()> {
        self.inner.reregister(poll, token_factory)
    }

    fn unregister(&mut self, poll: &mut Poll) -> calloop::Result<()> {
        self.inner.unregister(poll)
    }
}

/// Event emitted by the display dispatch source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaylandEvent {
    /// Client I/O is ready — dispatch and flush.
    Ready,
}

/// Retained calloop event source for the `Display` poll fd.
pub struct WaylandEventSource {
    inner: Generic<OwnedFd, io::Error>,
}

impl WaylandEventSource {
    /// Wrap a `Display` as a calloop source (dups the poll fd).
    pub fn new<D>(display: &Display<D>) -> io::Result<Self> {
        let fd = display.as_fd().try_clone_to_owned()?;
        Ok(Self {
            inner: Generic::new(fd, Interest::READ, Mode::Level),
        })
    }
}

impl std::fmt::Debug for WaylandEventSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WaylandEventSource").finish_non_exhaustive()
    }
}

impl EventSource for WaylandEventSource {
    type Event = WaylandEvent;
    type Metadata = ();
    type Ret = ();
    type Error = io::Error;

    fn process_events<F>(
        &mut self,
        readiness: Readiness,
        token: Token,
        mut callback: F,
    ) -> io::Result<PostAction>
    where
        F: FnMut(Self::Event, &mut Self::Metadata) -> Self::Ret,
    {
        self.inner.process_events(readiness, token, |_ready, _fd| {
            callback(WaylandEvent::Ready, &mut ());
            Ok(PostAction::Continue)
        })?;
        Ok(PostAction::Continue)
    }

    fn register(
        &mut self,
        poll: &mut Poll,
        token_factory: &mut TokenFactory,
    ) -> calloop::Result<()> {
        self.inner.register(poll, token_factory)
    }

    fn reregister(
        &mut self,
        poll: &mut Poll,
        token_factory: &mut TokenFactory,
    ) -> calloop::Result<()> {
        self.inner.reregister(poll, token_factory)
    }

    fn unregister(&mut self, poll: &mut Poll) -> calloop::Result<()> {
        self.inner.unregister(poll)
    }
}

fn calloop_err(err: calloop::Error) -> io::Error {
    io::Error::other(err.to_string())
}

/// Production Wayland event loop: retained calloop loop + display + sources.
pub struct WaylandRuntime {
    display: WaylandDisplay,
    event_loop: EventLoop<'static, WaylandDisplay>,
    signal: calloop::LoopSignal,
    _listen_token: Option<RegistrationToken>,
    _dispatch_token: RegistrationToken,
}

impl WaylandRuntime {
    /// Build the production runtime around a display with a real listening socket.
    pub fn new(mut display: WaylandDisplay) -> io::Result<Self> {
        let event_loop: EventLoop<'static, WaylandDisplay> =
            EventLoop::try_new().map_err(calloop_err)?;
        let handle = event_loop.handle();

        let listen_token = match display.create_listen_source()? {
            Some(source) => Some(
                handle
                    .insert_source(source, |_event, _, display: &mut WaylandDisplay| {
                        if let Err(err) = display.accept_all_clients() {
                            display.record_error("accept client", err);
                        }
                    })
                    .map_err(|err| io::Error::other(err.to_string()))?,
            ),
            None => return Err(io::Error::other("Wayland display has no listening socket")),
        };

        let dispatch_source = display.create_dispatch_source()?;
        let dispatch_token = handle
            .insert_source(
                dispatch_source,
                |_event, _, display: &mut WaylandDisplay| {
                    if let Err(err) = display.dispatch_clients() {
                        display.record_error("dispatch clients", err);
                    }
                    if let Err(err) = display.flush() {
                        display.record_error("flush clients", err);
                    }
                },
            )
            .map_err(|err| io::Error::other(err.to_string()))?;

        let signal = event_loop.get_signal();

        display.flush()?;

        Ok(Self {
            display,
            event_loop,
            signal,
            _listen_token: listen_token,
            _dispatch_token: dispatch_token,
        })
    }

    /// Borrow the display.
    pub fn display(&self) -> &WaylandDisplay {
        &self.display
    }

    /// Mutably borrow the display.
    pub fn display_mut(&mut self) -> &mut WaylandDisplay {
        &mut self.display
    }

    /// Cloneable handle used to stop/wakeup the loop.
    pub fn stop_handle(&self) -> calloop::LoopSignal {
        self.signal.clone()
    }

    /// Request the retained loop to stop and wake it promptly.
    pub fn stop(&self) {
        self.signal.stop();
        self.signal.wakeup();
    }

    /// Dispatch one bounded turn of the retained calloop loop and flush.
    pub fn dispatch_bounded(&mut self, timeout: Duration) -> io::Result<()> {
        let Self {
            display, event_loop, ..
        } = self;
        event_loop
            .dispatch(timeout, display)
            .map_err(calloop_err)?;
        if let Err(err) = display.flush() {
            display.record_error("flush clients", err);
        }
        match display.take_fatal_error() {
            Some(err) => Err(io::Error::other(err)),
            None => Ok(()),
        }
    }

    /// Schedule a stop of the retained loop after `after`, using an in-loop
    /// timer.  Safe to call before `run`, since the timer is registered on the
    /// same loop and cannot race the loop's own start.
    pub fn stop_after(&self, after: Duration) -> io::Result<()> {
        let signal = self.signal.clone();
        self.event_loop
            .handle()
            .insert_source(calloop::timer::Timer::from_duration(after), move |_, _, _| {
                signal.stop();
                signal.wakeup();
                calloop::timer::TimeoutAction::Drop
            })
            .map(|_| ())
            .map_err(|err| io::Error::other(err.to_string()))
    }

    /// Bounded production runner for tests: dispatch until `should_stop`
    /// returns true or the display requests shutdown, then stop via LoopSignal.
    pub fn run_until<F>(&mut self, mut should_stop: F) -> io::Result<()>
    where
        F: FnMut() -> bool,
    {
        let signal = self.signal.clone();
        let Self {
            display, event_loop, ..
        } = self;
        event_loop
            .run(
                Some(Duration::from_millis(16)),
                display,
                move |display: &mut WaylandDisplay| {
                    if should_stop() || display.is_shutdown_requested() || display.fatal_error().is_some() {
                        signal.stop();
                        signal.wakeup();
                    }
                },
            )
            .map_err(calloop_err)?;

        if let Some(err) = display.take_fatal_error() {
            return Err(io::Error::other(err));
        }
        Ok(())
    }

    /// Production runner: runs until the loop stop signal is triggered.
    pub fn run(&mut self) -> io::Result<()> {
        self.run_until(|| false)
    }
}
