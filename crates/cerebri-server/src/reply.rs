//! Errors as spec/api-v1.yaml describes them.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use cerebri_core::Error;
use serde_json::json;

#[derive(Debug)]
pub struct Failure {
    status: StatusCode,
    code: &'static str,
    message: String,
    retry: bool,
    /// The item it is about.
    id: Option<String>,
}

pub type Reply<T> = Result<T, Failure>;

impl Failure {
    fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Failure { status, code, message: message.into(), retry: false, id: None }
    }

    /// For a response that has already begun.
    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "invalid_request", message)
    }

    pub fn token() -> Self {
        let message = "The token is missing, wrong or revoked.";
        Self::new(StatusCode::UNAUTHORIZED, "token_invalid", message)
    }

    pub fn sign_in() -> Self {
        let message = "Open Cerebri with: cerebri open";
        Self::new(StatusCode::UNAUTHORIZED, "sign_in_needed", message)
    }

    pub fn scope(name: &str) -> Self {
        let message = format!("This token does not allow {name}.");
        Self::new(StatusCode::FORBIDDEN, "scope_missing", message)
    }

    pub fn host_refused() -> Self {
        Self::new(StatusCode::FORBIDDEN, "host_refused", "Requests from here are not accepted.")
    }

    pub fn not_found() -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", "There is no such thing.")
    }

    pub fn already_saved(id: &str) -> Self {
        let message = "This address is already in your library.";
        Failure { id: Some(id.into()), ..Self::new(StatusCode::CONFLICT, "already_saved", message) }
    }

    fn internal(error: &Error) -> Self {
        tracing::error!(%error, "request failed");
        let message = match error {
            Error::Io(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                "macOS does not let Cerebri use a file in its library. Allow it in System \
                 Settings, under Privacy & Security, Files & Folders."
                    .to_owned()
            }
            Error::Io(e) if e.kind() == std::io::ErrorKind::NotFound => {
                "A file of the library is missing. It may have been moved or deleted in Finder."
                    .to_owned()
            }
            Error::Io(e) => format!("Cerebri could not read or write a file of its library: {e}."),
            other => format!("Cerebri could not read or write its database: {other}."),
        };
        let status = StatusCode::INTERNAL_SERVER_ERROR;
        Failure { retry: true, ..Self::new(status, "internal", message) }
    }
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        match error {
            Error::Invalid(why) => Self::invalid(why),
            Error::NotFound => Self::not_found(),
            Error::KeyReused => Self::new(
                StatusCode::CONFLICT,
                "idempotency_key_reused",
                "This key was used for a different item.",
            ),
            Error::Checksum => Failure {
                retry: true,
                ..Self::new(
                    StatusCode::BAD_REQUEST,
                    "checksum_mismatch",
                    "The file arrived damaged. Nothing was saved.",
                )
            },
            Error::TooLarge => Self::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "file_too_large",
                "The file is larger than 100 MB.",
            ),
            Error::Unsupported => Self::new(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "type_unsupported",
                "The content of the file does not fit its kind.",
            ),
            Error::Refused(code @ "images_off", why) => Self::new(StatusCode::FORBIDDEN, code, why),
            Error::Refused(code, why) => Failure {
                retry: code == "approval_pending",
                ..Self::new(StatusCode::CONFLICT, code, why)
            },
            Error::Conflict(why) => Self::new(StatusCode::CONFLICT, "conflict", why),
            Error::Io(e) if e.kind() == std::io::ErrorKind::StorageFull => Failure {
                retry: true,
                ..Self::new(
                    StatusCode::INSUFFICIENT_STORAGE,
                    "disk_full",
                    "The disk is full. Nothing was saved.",
                )
            },
            other => Self::internal(&other),
        }
    }
}

impl From<std::io::Error> for Failure {
    fn from(error: std::io::Error) -> Self {
        Error::Io(error).into()
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let mut body = json!({
            "error": { "code": self.code, "message": self.message, "retry": self.retry }
        });
        if let Some(id) = self.id {
            body["error"]["item_id"] = json!(id);
        }
        (self.status, Json(body)).into_response()
    }
}
