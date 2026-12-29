//! Smithay event loop integration via calloop.
//!
//! Wraps a Smithay [`Display`] as a calloop event source so that the
//! production event loop calls `dispatch_clients` + `flush_clients` when
//! the display socket is ready for I/O.

use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::io::{AsRawFd, BorrowedFd};

use calloop::{EventSource, Interest, Mode, Poll, PostAction, Readiness, Token, TokenFactory};

/// Event emitted by the Wayland event source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaylandEvent {
    /// The Wayland display socket is ready for I/O.
    /// The production code should call `dispatch_clients` + `flush_clients`.
    Ready,
}

/// A calloop event source that drives a Smithay Wayland display.
///
/// When calloop reports that the display's file descriptor is ready,
/// [`process_events`] returns and the callback fires with `WaylandEvent::Ready`,
/// at which point the production code calls `dispatch_clients` + `flush_clients`
/// on the display to process client requests and send responses.
pub struct WaylandEventSource {
    /// The underlying file descriptor from the Wayland display.
    fd: OwnedFd,
}

impl WaylandEventSource {
    /// Create a new event source from a Smithay Wayland display.
    pub fn new<D>(display: &smithay::reexports::wayland_server::Display<D>) -> Self {
        let raw_fd = display.as_fd().as_raw_fd();
        let fd: OwnedFd = unsafe { BorrowedFd::borrow_raw(raw_fd) }
            .try_clone_to_owned()
            .unwrap();
        Self { fd }
    }
}

impl std::fmt::Debug for WaylandEventSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WaylandEventSource")
            .field("fd", &self.fd.as_raw_fd())
            .finish()
    }
}

// ─── Calloop EventSource ────────────────────────────────────────────────────

impl EventSource for WaylandEventSource {
    type Event = WaylandEvent;
    type Metadata = ();
    type Ret = ();
    type Error = io::Error;

    fn process_events<F>(
        &mut self,
        _readiness: Readiness,
        _token: Token,
        mut callback: F,
    ) -> io::Result<PostAction>
    where
        F: FnMut(Self::Event, &mut Self::Metadata) -> Self::Ret,
    {
        // Signal readiness via the calloop callback so the event loop
        // knows the display socket has data to process.
        callback(WaylandEvent::Ready, &mut ());
        Ok(PostAction::Continue)
    }

    fn register(
        &mut self,
        poll: &mut Poll,
        token_factory: &mut TokenFactory,
    ) -> calloop::Result<()> {
        let cloned_fd: OwnedFd = unsafe { BorrowedFd::borrow_raw(self.fd.as_raw_fd()) }
            .try_clone_to_owned()
            .map_err(|e| calloop::Error::IoError(e))?;

        calloop::generic::Generic::<OwnedFd>::new(
            cloned_fd,
            Interest::READ,
            Mode::Level,
        )
        .register(poll, token_factory)
        .map(|_| ())
    }

    fn reregister(
        &mut self,
        _poll: &mut Poll,
        _token_factory: &mut TokenFactory,
    ) -> calloop::Result<()> {
        Ok(())
    }

    fn unregister(&mut self, _poll: &mut Poll) -> calloop::Result<()> {
        Ok(())
    }
}
