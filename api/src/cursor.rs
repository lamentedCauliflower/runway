//! The opaque keyset cursor for lists.
//!
//! A cursor is base64url of JSON holding the position the page stopped at,
//! never an offset, so a list stays stable while records are added. A malformed
//! cursor answers 400, not a silent restart from the beginning.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use runway_storage::catalogue::DesignerPosition;

use crate::error::ApiError;

/// The payload of a Designers cursor: the keyset position in normalised name
/// order.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Payload {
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
