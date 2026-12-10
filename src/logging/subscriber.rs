//! A small [`tracing`] subscriber: each event becomes one prefixed line (see [`super::line`])
//! handed to a sink. Kanbot's own events are kept from INFO up, other crates' from WARN
//! up. Spans are not tracked.

use std::fmt::{Debug, Write as _};
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::Utc;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::Interest;
use tracing::{Event, Level, Metadata, Subscriber};

use super::line::{review_line, service_line};

/// What follows the time on each line.
pub enum Tag {
    /// The event's level: `kanbot.log`.
    Level,
    /// A card id: `review.log`, written by `kanbot review <card>`.
    Card(String),
}

type Sink = Box<dyn Fn(&str) + Send + Sync>;

pub struct LineSubscriber {
    tag: Tag,
    sink: Sink,
    next_span: AtomicU64,
}

impl LineSubscriber {
    pub fn new(tag: Tag, sink: impl Fn(&str) + Send + Sync + 'static) -> Self {
        LineSubscriber {
            tag,
            sink: Box::new(sink),
            next_span: AtomicU64::new(1),
        }
    }
}

/// Kanbot's events from INFO up, everybody else's from WARN up.
fn wanted(meta: &Metadata<'_>) -> bool {
    let target = meta.target();
    let ours = target == "kanbot" || target.starts_with("kanbot::");
    let floor = if ours { Level::INFO } else { Level::WARN };
    *meta.level() <= floor
}

impl Subscriber for LineSubscriber {
    fn register_callsite(&self, meta: &'static Metadata<'static>) -> Interest {
        // Asked again on each event, so scoped subscribers in tests do not share a cached
        // answer.
        if wanted(meta) {
            Interest::sometimes()
        } else {
            Interest::never()
        }
    }

    fn enabled(&self, meta: &Metadata<'_>) -> bool {
        wanted(meta)
    }

    fn max_level_hint(&self) -> Option<tracing::level_filters::LevelFilter> {
        Some(tracing::level_filters::LevelFilter::INFO)
    }

    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(self.next_span.fetch_add(1, Ordering::Relaxed))
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}

    fn record_follows_from(&self, _: &Id, _: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut fields = Fields::default();
        event.record(&mut fields);
        let msg = fields.message + &fields.rest;
        let now = Utc::now();
        let line = match &self.tag {
            Tag::Level => service_line(now, *event.metadata().level(), &msg),
            Tag::Card(card) => review_line(now, card, &msg),
        };
        (self.sink)(&line);
    }

    fn enter(&self, _: &Id) {}

    fn exit(&self, _: &Id) {}
}

/// The `message` field, then ` name=value` for the others.
#[derive(Default)]
struct Fields {
    message: String,
    rest: String,
}

impl Visit for Fields {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message.push_str(value);
        } else {
            let _ = write!(self.rest, " {}={value}", field.name());
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        if field.name() == "message" {
            let _ = write!(self.message, "{value:?}");
        } else {
            let _ = write!(self.rest, " {}={value:?}", field.name());
        }
    }
}
