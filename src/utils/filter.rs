use ruma::{serde::Raw, OwnedRoomId, OwnedUserId};
use serde::Deserialize;

fn inclusion<T, F: for<'a> Deserialize<'a> + PartialEq>(
    event: &Raw<T>,
    field: &str,
    include: Option<&Vec<F>>,
    exclude: &[F],
) -> bool {
    let value = event
        .get_field::<F>(field)
        .expect("room events should deserialize")
        .expect("field should exist");

    include
        .map(|v| v.iter().any(|item| *item == value))
        .unwrap_or(true)
        && exclude.iter().all(|item| *item != value)
}

pub fn rooms<T>(
    event: &Raw<T>,
    rooms: Option<&Vec<OwnedRoomId>>,
    not_rooms: &[OwnedRoomId],
) -> bool {
    inclusion(event, "room_id", rooms, not_rooms)
}

pub fn senders<T>(
    event: &Raw<T>,
    senders: Option<&Vec<OwnedUserId>>,
    not_senders: &[OwnedUserId],
) -> bool {
    inclusion(event, "sender", senders, not_senders)
}

pub fn types<T>(event: &Raw<T>, types: Option<&Vec<String>>, not_types: &[String]) -> bool {
    inclusion(event, "event_type", types, not_types)
}
