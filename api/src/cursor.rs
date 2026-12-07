//! The opaque keyset cursor for lists.
//!
//! A cursor is base64url of JSON holding the position the page stopped at,
//! never an offset, so a list stays stable while records are added. A malformed
//! cursor answers 400, not a silent restart from the beginning.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use runway_storage::admin::MergeCandidatePosition;
use runway_storage::catalogue::{
    CollectionPosition, DesignerPosition, DesignerSearchPosition, ImagePosition,
    NewestImagePosition, ShuffleImagePosition,
};
use runway_storage::{AdminActionId, CollectionId, DesignerId, ImageCollectionId, ImageId};

use crate::error::ApiError;

/// The payload of a Designers cursor: the keyset position in normalised name
/// order.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Payload {
    name: String,
    id: i64,
}

/// The payload of a ranked search cursor: the trigram distance and the name
/// and id that break its ties.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchPayload {
    distance: f32,
    name: String,
    id: i64,
}

pub fn encode_designer(position: &DesignerPosition) -> String {
    let payload = Payload {
        name: position.normalised_name.clone(),
        id: position.id.get(),
    };
    let bytes = serde_json::to_vec(&payload).expect("a cursor payload serialises");
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn decode_designer(cursor: &str) -> Result<DesignerPosition, ApiError> {
    let bytes = URL_SAFE_NO_PAD.decode(cursor).map_err(|_| malformed())?;
    let payload: Payload = serde_json::from_slice(&bytes).map_err(|_| malformed())?;
    Ok(DesignerPosition {
        normalised_name: payload.name,
        id: DesignerId::new(payload.id),
    })
}

/// The payload of a Collections cursor: the keyset position in newest-first
/// Season order.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CollectionPayload {
    year: i16,
    term: String,
    id: i64,
}

pub fn encode_collection(position: &CollectionPosition) -> String {
    let payload = CollectionPayload {
        year: position.season_year,
        term: position.season_term.as_str().to_string(),
        id: position.id.get(),
    };
    let bytes = serde_json::to_vec(&payload).expect("a cursor payload serialises");
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn decode_collection(cursor: &str) -> Result<CollectionPosition, ApiError> {
    let bytes = URL_SAFE_NO_PAD.decode(cursor).map_err(|_| malformed())?;
    let payload: CollectionPayload = serde_json::from_slice(&bytes).map_err(|_| malformed())?;
    let term = crate::routes::SeasonTerm::parse(&payload.term).ok_or_else(malformed)?;
    Ok(CollectionPosition {
        season_year: payload.year,
        season_term: term.into(),
        id: CollectionId::new(payload.id),
    })
}

/// The payload of an Images cursor: the keyset position in position order.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ImagePayload {
    position: i32,
    id: i64,
}

pub fn encode_image(position: &ImagePosition) -> String {
    let payload = ImagePayload {
        position: position.position,
        id: position.id.get(),
    };
    let bytes = serde_json::to_vec(&payload).expect("a cursor payload serialises");
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn decode_image(cursor: &str) -> Result<ImagePosition, ApiError> {
    let bytes = URL_SAFE_NO_PAD.decode(cursor).map_err(|_| malformed())?;
    let payload: ImagePayload = serde_json::from_slice(&bytes).map_err(|_| malformed())?;
    Ok(ImagePosition {
        position: payload.position,
        id: ImageId::new(payload.id),
    })
}

/// The payload of a Merge Candidates cursor: the similarity and the pair ids
/// that break its ties.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CandidatePayload {
    similarity: f32,
    designer: i64,
    other: i64,
}

pub fn encode_merge_candidate(position: &MergeCandidatePosition) -> String {
    let payload = CandidatePayload {
        similarity: position.similarity,
        designer: position.designer_id.get(),
        other: position.other_designer_id.get(),
    };
    let bytes = serde_json::to_vec(&payload).expect("a cursor payload serialises");
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn decode_merge_candidate(cursor: &str) -> Result<MergeCandidatePosition, ApiError> {
    let bytes = URL_SAFE_NO_PAD.decode(cursor).map_err(|_| malformed())?;
    let payload: CandidatePayload = serde_json::from_slice(&bytes).map_err(|_| malformed())?;
    Ok(MergeCandidatePosition {
        similarity: payload.similarity,
        designer_id: DesignerId::new(payload.designer),
        other_designer_id: DesignerId::new(payload.other),
    })
}

fn malformed() -> ApiError {
    ApiError::bad_request("invalid_cursor", "the cursor is malformed")
}

/// The payload of a newest-first Image feed cursor.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct NewestImagePayload {
    year: i16,
    term: String,
    collection: i64,
    image_collection: i64,
    position: i32,
    id: i64,
}

pub fn encode_newest_image(position: &NewestImagePosition) -> String {
    let payload = NewestImagePayload {
        year: position.season_year,
        term: position.season_term.as_str().to_string(),
        collection: position.collection_id.get(),
        image_collection: position.image_collection_id.get(),
        position: position.position,
        id: position.id.get(),
    };
    let bytes = serde_json::to_vec(&payload).expect("a cursor payload serialises");
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn decode_newest_image(cursor: &str) -> Result<NewestImagePosition, ApiError> {
    let bytes = URL_SAFE_NO_PAD.decode(cursor).map_err(|_| malformed())?;
    let payload: NewestImagePayload = serde_json::from_slice(&bytes).map_err(|_| malformed())?;
    Ok(NewestImagePosition {
        season_year: payload.year,
        season_term: crate::routes::SeasonTerm::parse(&payload.term)
            .ok_or_else(malformed)?
            .into(),
        collection_id: CollectionId::new(payload.collection),
        image_collection_id: ImageCollectionId::new(payload.image_collection),
        position: payload.position,
        id: ImageId::new(payload.id),
    })
}

/// The payload of a shuffled Image feed cursor.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ShuffleImagePayload {
    key: i64,
    id: i64,
    start: i64,
    wrapped: bool,
}

pub fn encode_shuffle_image(position: &ShuffleImagePosition) -> String {
    let payload = ShuffleImagePayload {
        key: position.key,
        id: position.id.get(),
        start: position.start_key,
        wrapped: position.wrapped,
    };
    let bytes = serde_json::to_vec(&payload).expect("a cursor payload serialises");
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn decode_shuffle_image(cursor: &str) -> Result<ShuffleImagePosition, ApiError> {
    let bytes = URL_SAFE_NO_PAD.decode(cursor).map_err(|_| malformed())?;
    let payload: ShuffleImagePayload = serde_json::from_slice(&bytes).map_err(|_| malformed())?;
    Ok(ShuffleImagePosition {
        key: payload.key,
        id: ImageId::new(payload.id),
        start_key: payload.start,
        wrapped: payload.wrapped,
    })
}

pub fn encode_designer_search(position: &DesignerSearchPosition) -> String {
    let payload = SearchPayload {
        distance: position.distance,
        name: position.normalised_name.clone(),
        id: position.id.get(),
    };
    let bytes = serde_json::to_vec(&payload).expect("a cursor payload serialises");
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn decode_designer_search(cursor: &str) -> Result<DesignerSearchPosition, ApiError> {
    let bytes = URL_SAFE_NO_PAD.decode(cursor).map_err(|_| malformed())?;
    let payload: SearchPayload = serde_json::from_slice(&bytes).map_err(|_| malformed())?;
    Ok(DesignerSearchPosition {
        distance: payload.distance,
        normalised_name: payload.name,
        id: DesignerId::new(payload.id),
    })
}

/// The payload of a list ordered by a record's own id.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct IdPayload {
    id: i64,
}

pub fn encode_id(id: i64) -> String {
    let bytes = serde_json::to_vec(&IdPayload { id }).expect("a cursor payload serialises");
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn decode_id(cursor: &str) -> Result<i64, ApiError> {
    let bytes = URL_SAFE_NO_PAD.decode(cursor).map_err(|_| malformed())?;
    let payload: IdPayload = serde_json::from_slice(&bytes).map_err(|_| malformed())?;
    Ok(payload.id)
}

/// The payload of an audit log cursor: the id of the last action a page held.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct AuditPayload {
    id: i64,
}

pub fn encode_audit(id: AdminActionId) -> String {
    let payload = AuditPayload { id: id.get() };
    let bytes = serde_json::to_vec(&payload).expect("a cursor payload serialises");
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn decode_audit(cursor: &str) -> Result<AdminActionId, ApiError> {
    let bytes = URL_SAFE_NO_PAD.decode(cursor).map_err(|_| malformed())?;
    let payload: AuditPayload = serde_json::from_slice(&bytes).map_err(|_| malformed())?;
    Ok(AdminActionId::new(payload.id))
}
