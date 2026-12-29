#[derive(Debug)]
pub(crate) enum EventDisposition<Event>
where
    Event: HandledEvent,
{
    Ignore,
    Handle(Event),
}

pub(crate) trait HandledEvent {}
