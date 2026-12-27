//! CouchDB documents: how an [`Item`] or [`Completion`] looks on the server, and back.
//!
//! One document per row, keyed by type and UUID:
//!
//! ```text
//! { "_id": "item:<uuid>", "_rev": "3-ab…", "type": "item", "v": 1,
//!   "kind": "task", "title": "…", "notes": null, "priority": "high",
//!   "date": "2026-12-25", "repeat": "every:2:weeks", "keep_after_pass": false,
//!   "completed_at": null, "created_at": "…Z", "updated_at": "…Z", "deleted": false }
//!
//! { "_id": "completion:<uuid>", "type": "completion", "v": 1, "item_id": "…",
//!   "completed_at": "…Z", "title_snapshot": "…", "priority_snapshot": "high",
//!   "was_overdue": false }
//! ```
//!
//! Every field uses exactly the same text format as the SQLite columns (see `db.rs`), so a
//! document turns into a row and back without losing anything. We write the JSON by hand
//! instead of deriving it from the structs, so that renaming a Rust field can never silently
//! change what's on the server.
//!
//! `v` is the *document format version*. A device that sees a newer `v` than it understands
//! skips that document (and says "update zerohour") instead of misreading it.
//!
//! - `v: 1`: the original format.
//! - `v: 2`: adds what older builds can't represent: a `"due_time": "14:00"` field (local
//!   wall-clock time), and weekday-set repeats (`"repeat": "days:mon,tue,wed,thu"`), which
//!   an older build would otherwise reject as an unknown repeat. Only items that *use* a v2 feature are written as `v: 2`; everything
//!   else stays `v: 1`, so devices that haven't updated yet keep syncing all other items. An
//!   older device also can't overwrite a v2 document: it never recorded that version's
//!   `_rev`, so CouchDB rejects its write as a conflict.
//! - `v: 3`: adds Nth-weekday repeats (`"repeat": "nth:4:thu:nov"`, `"nth:1:fri:monthly"`).
//!   A build that knows v2 would accept a v2 document, fail on the unknown repeat and drop it
//!   silently as broken; as v3, it skips it as *newer* and says "update zerohour" instead.
//!   Again only the items that use the rule are written as v3; everything else keeps the
//!   version it had (1 or 2), so the other items still sync with older devices.
//! - `v: 4`: used only by an unreleased test build of an earlier design (a "remind N days
//!   before" window). This build still reads such a document, as a v3 one: its
//!   `remind_days_before` field and its `reminders_stopped_for` (which meant something else
//!   then) are ignored. Nothing writes v4 any more.
//! - `v: 5`: adds ranges and daily reminders: `"end_date": "2026-12-24"` (an event's last day,
//!   or the last day a repeating task repeats) and `"reminders_stopped_for": "2026-12-01"`
//!   (the start of the event occurrence whose daily reminders were stopped), each written
//!   only when set. The bump matters even though these are plain new fields: an older build
//!   reading the item would ignore fields it doesn't know, and on its next edit write the
//!   item back *without* them, silently wiping the range. As v5, older builds skip the item
//!   instead. Only items that use either field are written as v5; it skips v4 so that a
//!   stray v4 document can never be mistaken for the new format.
//! - `v: 6`: adds `"location": "Elm St office"`, written only when set. The bump is there for the
//!   same reason as v5: an older build would ignore the field and drop it on its next edit.
//!   Only items with a location are written as v6, whatever else they use; clearing the
//!   location takes the item back to the version it needs without one.
//!
//! Deletions use our own `"deleted": true`, not CouchDB's `_deleted`: a CouchDB deletion
//! ("tombstone") throws away every field, including the `updated_at` that conflict
//! resolution needs.

use chrono::NaiveDate;
use serde_json::{Value, json};

use crate::db::{date_from_db, date_to_db, time_from_db, time_to_db, ts_from_db, ts_to_db};
use crate::model::{Completion, Item, Kind, Priority, RepeatRule};

/// The newest document format this build understands (and writes, when an item needs it).
pub const DOC_VERSION: u64 = 6;

/// The version of the earlier, unreleased design (see the module docs): read, but its extra
/// fields are ignored.
const ABANDONED_V4: u64 = 4;

/// The format version an item needs: the lowest one that can represent it, so older builds
/// keep syncing everything they can read.
///
/// - 6: a location (whatever else it has).
/// - 5: an end date or a stop marker.
/// - 3: an Nth-weekday repeat.
/// - 2: a due time or a weekday-set repeat.
/// - 1: everything else.
///
/// (4 is never written; see the module docs.)
pub fn item_doc_version(item: &Item) -> u64 {
    // Newest feature first: the first match is the lowest version that can hold everything.
    if item.location.is_some() {
        return 6;
    }
    if item.end_date.is_some() || item.reminders_stopped_for.is_some() {
        return 5;
    }
    // `matches!(value, pattern)` is true if the value fits the pattern; `{ .. }` ignores
    // the fields.
    if matches!(item.repeat, RepeatRule::NthWeekday { .. }) {
        return 3;
    }
    let weekday_repeat = matches!(item.repeat, RepeatRule::Weekdays(_));
    if item.due_time.is_some() || weekday_repeat {
        2
    } else {
        1
    }
}

/// `_id` prefix for item documents.
const ITEM_PREFIX: &str = "item:";
/// `_id` prefix for completion documents.
const COMPLETION_PREFIX: &str = "completion:";

/// The CouchDB `_id` of an item.
pub fn item_doc_id(item_id: &str) -> String {
    format!("{ITEM_PREFIX}{item_id}")
}

/// The CouchDB `_id` of a completion.
pub fn completion_doc_id(completion_id: &str) -> String {
    format!("{COMPLETION_PREFIX}{completion_id}")
}

/// What a CouchDB `_id` refers to locally.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocRef {
    /// An item, with its local id (the UUID).
    Item(String),
    /// A completion, with its local id.
    Completion(String),
}

impl DocRef {
    /// Reads an `_id`. Returns `None` for documents that aren't ours (e.g. `_design/...`).
    pub fn parse(doc_id: &str) -> Option<DocRef> {
        // `strip_prefix` returns the rest of the string if it started with the prefix.
        if let Some(id) = doc_id.strip_prefix(ITEM_PREFIX) {
            Some(DocRef::Item(id.to_string()))
        } else {
            doc_id
                .strip_prefix(COMPLETION_PREFIX)
                .map(|id| DocRef::Completion(id.to_string()))
        }
    }
}

/// An item as a CouchDB document. `rev` is the current `_rev` when updating an existing
/// document, or `None` when creating it.
pub fn item_to_doc(item: &Item, rev: Option<&str>) -> Value {
    let mut doc = json!({
        "_id": item_doc_id(&item.id),
        "type": "item",
        "v": item_doc_version(item),
        "kind": item.kind.as_str(),
        "title": item.title,
        "notes": item.notes,
        "priority": item.priority.as_str(),
        "date": item.date.map(date_to_db),
        "repeat": item.repeat.to_db_string(),
        "keep_after_pass": item.keep_after_pass,
        "completed_at": item.completed_at.map(ts_to_db),
        "created_at": ts_to_db(item.created_at),
        "updated_at": ts_to_db(item.updated_at),
        "deleted": item.deleted,
    });
    // v2 fields are only written when used, so v1 documents look exactly as before.
    if let (Some(time), Some(object)) = (item.due_time, doc.as_object_mut()) {
        object.insert("due_time".into(), Value::String(time_to_db(time)));
    }
    // v5 fields, likewise only when set.
    if let Some(object) = doc.as_object_mut() {
        if let Some(end) = item.end_date {
            object.insert("end_date".into(), Value::String(date_to_db(end)));
        }
        if let Some(start) = item.reminders_stopped_for {
            object.insert(
                "reminders_stopped_for".into(),
                Value::String(date_to_db(start)),
            );
        }
    }
    // The v6 field, likewise.
    if let (Some(location), Some(object)) = (&item.location, doc.as_object_mut()) {
        object.insert("location".into(), Value::String(location.clone()));
    }
    add_rev(&mut doc, rev);
    doc
}

/// A completion as a CouchDB document (see [`item_to_doc`] for `rev`).
pub fn completion_to_doc(completion: &Completion, rev: Option<&str>) -> Value {
    let mut doc = json!({
        "_id": completion_doc_id(&completion.id),
        "type": "completion",
        // Completions haven't changed format, so they stay readable by every build.
        "v": 1,
        "item_id": completion.item_id,
        "completed_at": ts_to_db(completion.completed_at),
        "title_snapshot": completion.title_snapshot,
        "priority_snapshot": completion.priority_snapshot.as_str(),
        "was_overdue": completion.was_overdue,
    });
    add_rev(&mut doc, rev);
    doc
}

/// Adds `"_rev"` to a document if we know it.
fn add_rev(doc: &mut Value, rev: Option<&str>) {
    if let (Some(rev), Some(object)) = (rev, doc.as_object_mut()) {
        object.insert("_rev".into(), Value::String(rev.to_string()));
    }
}

/// Why a document from the server couldn't be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocProblem {
    /// Written by a newer zerohour with a format this build doesn't know.
    NewerVersion(u64),
    /// Missing or malformed fields.
    Invalid(String),
}

/// Reads an item document. The `_id` must already be known to be an item.
pub fn item_from_doc(doc: &Value) -> Result<Item, DocProblem> {
    check_version(doc)?;
    let id = match DocRef::parse(&text(doc, "_id")?) {
        Some(DocRef::Item(id)) => id,
        _ => return Err(invalid("_id is not an item id")),
    };
    let kind = text(doc, "kind")?;
    let priority = text(doc, "priority")?;
    let repeat = text(doc, "repeat")?;
    Ok(Item {
        id,
        kind: Kind::parse(&kind).ok_or_else(|| invalid(format!("unknown kind '{kind}'")))?,
        title: text(doc, "title")?,
        notes: optional_text(doc, "notes")?,
        priority: Priority::parse(&priority)
            .ok_or_else(|| invalid(format!("unknown priority '{priority}'")))?,
        date: optional_text(doc, "date")?
            .map(|d| date_from_db(&d).map_err(|e| invalid(e.to_string())))
            .transpose()?,
        // Missing in v1 documents, which simply means "no time".
        due_time: optional_text(doc, "due_time")?
            .map(|t| time_from_db(&t).map_err(|e| invalid(e.to_string())))
            .transpose()?,
        repeat: RepeatRule::parse(&repeat)
            .ok_or_else(|| invalid(format!("unknown repeat '{repeat}'")))?,
        keep_after_pass: flag(doc, "keep_after_pass")?,
        completed_at: optional_text(doc, "completed_at")?
            .map(|t| timestamp(&t))
            .transpose()?,
        created_at: timestamp(&text(doc, "created_at")?)?,
        updated_at: timestamp(&text(doc, "updated_at")?)?,
        deleted: flag(doc, "deleted")?,
        // Missing before v5, which means "no end" and "not stopped". In a v4 document (the
        // abandoned design) they're ignored: `reminders_stopped_for` meant something else.
        end_date: v5_date(doc, "end_date")?,
        reminders_stopped_for: v5_date(doc, "reminders_stopped_for")?,
        // Missing in documents without one, which means "no location".
        location: optional_text(doc, "location")?,
    })
}

/// An optional date field that only counts in a v5 (or later) document; see [`ABANDONED_V4`].
fn v5_date(doc: &Value, field: &str) -> Result<Option<NaiveDate>, DocProblem> {
    if doc.get("v").and_then(Value::as_u64) == Some(ABANDONED_V4) {
        return Ok(None);
    }
    optional_text(doc, field)?
        .map(|d| date_from_db(&d).map_err(|e| invalid(e.to_string())))
        .transpose()
}

/// Reads a completion document. The `_id` must already be known to be a completion.
pub fn completion_from_doc(doc: &Value) -> Result<Completion, DocProblem> {
    check_version(doc)?;
    let id = match DocRef::parse(&text(doc, "_id")?) {
        Some(DocRef::Completion(id)) => id,
        _ => return Err(invalid("_id is not a completion id")),
    };
    let priority = text(doc, "priority_snapshot")?;
    Ok(Completion {
        id,
        item_id: text(doc, "item_id")?,
        completed_at: timestamp(&text(doc, "completed_at")?)?,
        title_snapshot: text(doc, "title_snapshot")?,
        priority_snapshot: Priority::parse(&priority)
            .ok_or_else(|| invalid(format!("unknown priority '{priority}'")))?,
        was_overdue: flag(doc, "was_overdue")?,
    })
}

/// Rejects documents written in a newer format than [`DOC_VERSION`].
fn check_version(doc: &Value) -> Result<(), DocProblem> {
    check_version_up_to(doc, DOC_VERSION)
}

/// Rejects documents written in a newer format than `newest`. Split out of [`check_version`]
/// so tests can ask what an older build (one whose newest is 2, say) does with a document.
fn check_version_up_to(doc: &Value, newest: u64) -> Result<(), DocProblem> {
    match doc.get("v").and_then(Value::as_u64) {
        Some(v) if v > newest => Err(DocProblem::NewerVersion(v)),
        Some(_) => Ok(()),
        None => Err(invalid("missing format version 'v'")),
    }
}

/// Shorthand for an [`DocProblem::Invalid`] with a message.
fn invalid(message: impl Into<String>) -> DocProblem {
    DocProblem::Invalid(message.into())
}

/// A required string field.
fn text(doc: &Value, field: &str) -> Result<String, DocProblem> {
    doc.get(field)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| invalid(format!("missing text field '{field}'")))
}

/// An optional string field: missing or `null` both mean `None`.
fn optional_text(doc: &Value, field: &str) -> Result<Option<String>, DocProblem> {
    match doc.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(invalid(format!("field '{field}' is not text"))),
    }
}

/// A required true/false field.
fn flag(doc: &Value, field: &str) -> Result<bool, DocProblem> {
    doc.get(field)
        .and_then(Value::as_bool)
        .ok_or_else(|| invalid(format!("missing true/false field '{field}'")))
}

/// An RFC 3339 timestamp field's text, parsed.
fn timestamp(text: &str) -> Result<chrono::DateTime<chrono::Utc>, DocProblem> {
    ts_from_db(text).map_err(|e| invalid(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Unit;
    use chrono::{NaiveDate, TimeZone, Utc};

    fn sample_item() -> Item {
        let now = Utc.with_ymd_and_hms(2026, 10, 8, 14, 3, 0).unwrap();
        let mut item = Item::new(Kind::Task, "Renew registration", now);
        item.notes = Some("bring the form".into());
        item.priority = Priority::High;
        item.date = NaiveDate::from_ymd_opt(2026, 12, 25);
        item.repeat = RepeatRule::EveryN {
            n: 2,
            unit: Unit::Weeks,
        };
        item.completed_at = Some(now);
        item
    }

    #[test]
    fn item_round_trips_through_a_document() {
        let item = sample_item();
        let doc = item_to_doc(&item, Some("3-abc"));
        assert_eq!(doc["_id"], format!("item:{}", item.id));
        assert_eq!(doc["_rev"], "3-abc");
        assert_eq!(doc["repeat"], "every:2:weeks");
        assert_eq!(doc["updated_at"], "2026-10-08T14:03:00.000Z");
        assert_eq!(item_from_doc(&doc).unwrap(), item);
    }

    #[test]
    fn only_items_with_a_due_time_are_version_2() {
        let mut item = sample_item();
        let plain = item_to_doc(&item, None);
        assert_eq!(plain["v"], 1);
        assert!(
            plain.get("due_time").is_none(),
            "v1 documents look exactly as before"
        );

        item.due_time = chrono::NaiveTime::from_hms_opt(14, 0, 0);
        let timed = item_to_doc(&item, None);
        assert_eq!(timed["v"], 2);
        assert_eq!(timed["due_time"], "14:00");
        assert_eq!(item_from_doc(&timed).unwrap(), item);
    }

    #[test]
    fn weekday_repeats_are_version_2() {
        let mut item = sample_item();
        item.repeat = RepeatRule::Weekdays(crate::model::DaySet::MON_THU);
        let doc = item_to_doc(&item, None);
        assert_eq!(doc["v"], 2);
        assert_eq!(doc["repeat"], "days:mon,tue,wed,thu");
        assert_eq!(item_from_doc(&doc).unwrap(), item);
    }

    #[test]
    fn nth_weekday_repeats_are_version_3_and_nothing_else_is() {
        use crate::model::Ordinal;
        use chrono::{Month, Weekday};
        let mut item = sample_item();
        item.repeat = RepeatRule::NthWeekday {
            nth: Ordinal::Fourth,
            weekday: Weekday::Thu,
            month: Some(Month::November),
        };
        let doc = item_to_doc(&item, None);
        assert_eq!(doc["v"], 3);
        assert_eq!(doc["repeat"], "nth:4:thu:nov");
        assert_eq!(item_from_doc(&doc).unwrap(), item);
        // With a due time as well: still 3 (and the time comes back).
        item.due_time = chrono::NaiveTime::from_hms_opt(14, 0, 0);
        let doc = item_to_doc(&item, None);
        assert_eq!(doc["v"], 3);
        assert_eq!(item_from_doc(&doc).unwrap(), item);
        // Every other rule keeps the version it had before.
        item.due_time = None;
        item.repeat = RepeatRule::Yearly;
        assert_eq!(item_to_doc(&item, None)["v"], 1);
        item.repeat = RepeatRule::Weekdays(crate::model::DaySet::MON_THU);
        assert_eq!(item_to_doc(&item, None)["v"], 2);
    }

    #[test]
    fn a_build_that_only_knows_v2_skips_nth_weekday_documents_as_newer() {
        let mut item = sample_item();
        item.repeat = RepeatRule::NthWeekday {
            nth: crate::model::Ordinal::First,
            weekday: chrono::Weekday::Fri,
            month: None,
        };
        let doc = item_to_doc(&item, None);
        // NewerVersion is what makes the engine count it in `skipped_newer`, which the app
        // shows as "N synced item(s) need a newer zerohour" (not dropped as broken).
        assert_eq!(
            check_version_up_to(&doc, 2),
            Err(DocProblem::NewerVersion(3))
        );
        // A v2 document is still fine for that build.
        item.repeat = RepeatRule::Weekdays(crate::model::DaySet::MON_THU);
        assert_eq!(check_version_up_to(&item_to_doc(&item, None), 2), Ok(()));
    }

    /// A yearly Dec 1–24 event, as the Advent of Cyber one.
    fn advent(now: chrono::DateTime<Utc>) -> Item {
        let mut item = Item::new(Kind::Event, "Advent of Cyber", now);
        item.date = NaiveDate::from_ymd_opt(2026, 12, 1);
        item.repeat = RepeatRule::Yearly;
        item
    }

    #[test]
    fn end_dates_and_stops_are_version_5_and_round_trip() {
        let now = Utc.with_ymd_and_hms(2026, 11, 22, 10, 0, 0).unwrap();
        let mut event = advent(now);
        // Without the new fields: v1, and the fields are absent (not null).
        let doc = item_to_doc(&event, None);
        assert_eq!(doc["v"], 1);
        assert!(doc.get("end_date").is_none());
        assert!(doc.get("reminders_stopped_for").is_none());

        event.end_date = NaiveDate::from_ymd_opt(2026, 12, 24);
        let doc = item_to_doc(&event, None);
        assert_eq!(doc["v"], 5);
        assert_eq!(doc["end_date"], "2026-12-24");
        assert_eq!(item_from_doc(&doc).unwrap(), event);

        event.reminders_stopped_for = NaiveDate::from_ymd_opt(2026, 12, 1);
        let doc = item_to_doc(&event, None);
        assert_eq!(doc["reminders_stopped_for"], "2026-12-01");
        assert_eq!(item_from_doc(&doc).unwrap(), event);

        // A repeating task with an "until" date is v5 too, even on top of a v3 repeat.
        let mut task = Item::new(Kind::Task, "Advent of Cyber room", now);
        task.date = NaiveDate::from_ymd_opt(2026, 12, 1);
        task.repeat = RepeatRule::NthWeekday {
            nth: crate::model::Ordinal::First,
            weekday: chrono::Weekday::Mon,
            month: None,
        };
        task.end_date = NaiveDate::from_ymd_opt(2027, 6, 30);
        let doc = item_to_doc(&task, None);
        assert_eq!(doc["v"], 5);
        assert_eq!(item_from_doc(&doc).unwrap(), task);
    }

    #[test]
    fn older_builds_skip_only_the_items_with_an_end_date() {
        let now = Utc.with_ymd_and_hms(2026, 11, 22, 10, 0, 0).unwrap();
        let mut event = advent(now);
        assert_eq!(check_version_up_to(&item_to_doc(&event, None), 3), Ok(()));
        event.end_date = NaiveDate::from_ymd_opt(2026, 12, 24);
        // A v3 build (today's phone) and the abandoned v4 test build both skip it as newer.
        for older in [3, 4] {
            assert_eq!(
                check_version_up_to(&item_to_doc(&event, None), older),
                Err(DocProblem::NewerVersion(5))
            );
        }
    }

    #[test]
    fn only_items_with_a_location_are_version_6() {
        let now = Utc.with_ymd_and_hms(2026, 11, 22, 10, 0, 0).unwrap();
        // One item for each older version: plain, timed, Nth weekday, with an end date.
        let plain = Item::new(Kind::Task, "Doctor appointment", now);
        let mut timed = plain.clone();
        timed.due_time = chrono::NaiveTime::from_hms_opt(14, 0, 0);
        let mut nth = plain.clone();
        nth.repeat = RepeatRule::NthWeekday {
            nth: crate::model::Ordinal::First,
            weekday: chrono::Weekday::Fri,
            month: None,
        };
        let mut ranged = advent(now);
        ranged.end_date = NaiveDate::from_ymd_opt(2026, 12, 24);

        for (mut item, version) in [(plain, 1), (timed, 2), (nth, 3), (ranged, 5)] {
            // Without a location: the version it always had, and no such field.
            let before = item_to_doc(&item, None);
            assert_eq!(before["v"], version);
            assert!(before.get("location").is_none());
            // Builds from that version on still read it.
            assert_eq!(check_version_up_to(&before, version), Ok(()));

            // With one: v6, it comes back whole, and the last release (v5) skips it as newer.
            item.location = Some("Elm St office".into());
            let doc = item_to_doc(&item, None);
            assert_eq!(doc["v"], 6);
            assert_eq!(doc["location"], "Elm St office");
            assert_eq!(item_from_doc(&doc).unwrap(), item);
            assert_eq!(
                check_version_up_to(&doc, 5),
                Err(DocProblem::NewerVersion(6))
            );

            // Cleared again: exactly the document from before.
            item.location = None;
            assert_eq!(item_to_doc(&item, None), before);
        }
    }

    #[test]
    fn a_location_that_is_not_text_is_reported_as_broken() {
        let mut item = sample_item();
        item.location = Some("Elm St office".into());
        let mut doc = item_to_doc(&item, None);
        doc["location"] = json!(42);
        assert!(matches!(item_from_doc(&doc), Err(DocProblem::Invalid(_))));
    }

    #[test]
    fn a_stray_v4_document_is_read_with_its_old_fields_ignored() {
        let now = Utc.with_ymd_and_hms(2026, 11, 22, 10, 0, 0).unwrap();
        let event = advent(now);
        let mut doc = item_to_doc(&event, None);
        doc["v"] = json!(4);
        doc["remind_days_before"] = json!(23);
        doc["reminders_stopped_for"] = json!("2026-12-24");
        // Even a field named like a v5 one is not trusted in a v4 document.
        doc["end_date"] = json!("2026-12-24");
        assert_eq!(item_from_doc(&doc).unwrap(), event);
    }

    #[test]
    fn a_malformed_end_date_is_reported_as_broken() {
        let now = Utc.with_ymd_and_hms(2026, 11, 22, 10, 0, 0).unwrap();
        let mut event = advent(now);
        event.end_date = NaiveDate::from_ymd_opt(2026, 12, 24);
        for bad in [json!("Dec 24"), json!(24)] {
            let mut doc = item_to_doc(&event, None);
            doc["end_date"] = bad;
            assert!(matches!(item_from_doc(&doc), Err(DocProblem::Invalid(_))));
        }
    }

    #[test]
    fn a_build_that_only_knows_v1_skips_v2_documents() {
        // What an older build's check does with a v2 document: NewerVersion, i.e. skip it and
        // show "update zerohour". Simulated by asking for a version above ours.
        let mut doc = item_to_doc(&sample_item(), None);
        doc["v"] = json!(DOC_VERSION + 1);
        assert_eq!(
            item_from_doc(&doc),
            Err(DocProblem::NewerVersion(DOC_VERSION + 1))
        );
    }

    #[test]
    fn new_documents_have_no_rev() {
        let doc = item_to_doc(&sample_item(), None);
        assert!(doc.get("_rev").is_none());
    }

    #[test]
    fn completion_round_trips_through_a_document() {
        let completion = Completion {
            id: "c1".into(),
            item_id: "i1".into(),
            completed_at: Utc.with_ymd_and_hms(2026, 10, 8, 9, 0, 0).unwrap(),
            title_snapshot: "pay rent".into(),
            priority_snapshot: Priority::Low,
            was_overdue: true,
        };
        let doc = completion_to_doc(&completion, None);
        assert_eq!(doc["_id"], "completion:c1");
        assert_eq!(completion_from_doc(&doc).unwrap(), completion);
    }

    #[test]
    fn doc_ids_are_recognized() {
        assert_eq!(DocRef::parse("item:abc"), Some(DocRef::Item("abc".into())));
        assert_eq!(
            DocRef::parse("completion:abc"),
            Some(DocRef::Completion("abc".into()))
        );
        assert_eq!(DocRef::parse("_design/views"), None);
        assert_eq!(DocRef::parse("something-else"), None);
    }

    #[test]
    fn newer_format_and_bad_fields_are_reported() {
        let mut doc = item_to_doc(&sample_item(), None);
        doc["v"] = json!(DOC_VERSION + 1);
        assert_eq!(
            item_from_doc(&doc),
            Err(DocProblem::NewerVersion(DOC_VERSION + 1))
        );

        let mut doc = item_to_doc(&sample_item(), None);
        doc["priority"] = json!("urgent");
        assert!(matches!(item_from_doc(&doc), Err(DocProblem::Invalid(_))));

        let mut doc = item_to_doc(&sample_item(), None);
        doc.as_object_mut().unwrap().remove("title");
        assert!(matches!(item_from_doc(&doc), Err(DocProblem::Invalid(_))));
    }
}
