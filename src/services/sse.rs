//! Server-sent events from watch channels, for the tablet and the overlay
//! pages.

use axum::response::sse::{Event, KeepAlive, Sse};
use futures_util::{Stream, StreamExt, stream};
use std::convert::Infallible;
use tokio::sync::watch;

pub type Events = Result<Event, Infallible>;

/// A single `name` event.
pub fn once(name: &'static str, data: String) -> impl Stream<Item = Events> + Send + 'static {
    stream::iter([Ok(Event::default().event(name).data(data))])
}

/// One `name` event per change of `rx`, with `data` of the value; also one
/// with the current value on connect when `on_connect`. The stream ends
/// when the channel closes or `data` gives nothing.
pub fn watch_events<T, F>(
    mut rx: watch::Receiver<T>,
    name: &'static str,
    on_connect: bool,
    data: F,
) -> impl Stream<Item = Events> + Send + 'static
where
    T: Send + Sync + 'static,
    F: Fn(&T) -> Option<String> + Send + 'static,
{
    if !on_connect {
        rx.borrow_and_update();
    }
    stream::unfold(
        (rx, on_connect, data),
        move |(mut rx, now, data)| async move {
            if !now {
                rx.changed().await.ok()?;
            }
            let payload = data(&rx.borrow_and_update())?;
            Some((
                Ok(Event::default().event(name).data(payload)),
                (rx, false, data),
            ))
        },
    )
}

/// The response, which ends when `shutdown` turns true, so a graceful
/// shutdown does not wait for open streams forever.
pub fn respond(
    events: impl Stream<Item = Events> + Send + 'static,
    mut shutdown: watch::Receiver<bool>,
) -> Sse<impl Stream<Item = Events>> {
    let stopped = async move {
        let _ = shutdown.wait_for(|stop| *stop).await;
    };
    Sse::new(events.take_until(stopped)).keep_alive(KeepAlive::default())
}
