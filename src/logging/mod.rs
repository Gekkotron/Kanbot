//! The service's logs (docs/BEHAVIOR.md, "Logs"): `kanbot serve` writes one line per event
//! to stderr (`kanbot.log` under the service), `kanbot review <card>` one line per event
//! prefixed with the card to its stderr (`review.log`), and the serve loop keeps the files
//! of the log dir under [`rotate::MAX_LOG_BYTES`].

pub mod line;
pub mod rotate;
pub mod subscriber;

use std::io::Write;

use subscriber::{LineSubscriber, Tag};

/// Send `kanbot serve`'s events to stderr as `<time> <LEVEL> <message>` lines.
pub fn init_service() {
    install(Tag::Level);
}

/// Send `kanbot review <card>`'s events to stderr as `<time> <card> <message>` lines.
pub fn init_review(card: &str) {
    install(Tag::Card(card.to_string()));
}

/// Install the subscriber for the whole process, and log panics through it. A second call
/// changes nothing.
fn install(tag: Tag) {
    let sub = LineSubscriber::new(tag, |line: &str| {
        let _ = std::io::stderr().lock().write_all(line.as_bytes());
    });
    if tracing::subscriber::set_global_default(sub).is_ok() {
        std::panic::set_hook(Box::new(|info| tracing::error!("panic: {info}")));
    }
}

#[cfg(test)]
mod line_tests;
#[cfg(test)]
mod rotate_tests;
#[cfg(test)]
mod subscriber_tests;
