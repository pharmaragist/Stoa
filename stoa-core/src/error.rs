use std::path::Path;

use crate::api::CoreError;

pub fn classify_io(path: &Path, error: std::io::Error) -> CoreError {
    match error.kind() {
        std::io::ErrorKind::NotFound => CoreError::NotFound(path.to_path_buf()),
        std::io::ErrorKind::PermissionDenied => CoreError::PermissionDenied(path.to_path_buf()),
        std::io::ErrorKind::AlreadyExists => CoreError::AlreadyExists(path.to_path_buf()),
        _ => CoreError::Io(error),
    }
}
