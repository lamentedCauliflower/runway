//! The opaque keyset cursor for lists.
//!
//! A cursor is base64url of JSON holding the position the page stopped at,
//! never an offset, so a list stays stable while records are added. A malformed
//! cursor answers 400, not a silent restart from the beginning.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use runway_storage::catalogue::{DesignerPosition, DesignerSearchPosition};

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
        id: position.id,
    };
    let bytes = serde_json::to_vec(&payload).expect("a cursor payload serialises");
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn decode_designer(cursor: &str) -> Result<DesignerPosition, ApiError> {
    let bytes = URL_SAFE_NO_PAD.decode(cursor).map_err(|_| malformed())?;
    let payload: Payload = serde_json::from_slice(&bytes).map_err(|_| malformed())?;
    Ok(DesignerPosition {
        normalised_name: payload.name,
        id: payload.id,
    })
}

fn malformed() -> ApiError {
    ApiError::bad_request("invalid_cursor", "the cursor is malformed")
}

pub fn encode_designer_search(position: &DesignerSearchPosition) -> String {
    let payload = SearchPayload {
        distance: position.distance,
        name: position.normalised_name.clone(),
        id: position.id,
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
        id: payload.id,
    })
}
