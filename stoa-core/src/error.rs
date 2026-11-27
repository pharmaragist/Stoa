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

#[cfg(test)]
mod tests {
    use std::io::{Error, ErrorKind};
    use std::path::Path;

    use super::classify_io;
    use crate::api::CoreError;

    #[test]
    fn maps_not_found() {
        let classified = classify_io(Path::new("/missing"), Error::from(ErrorKind::NotFound));
        assert!(matches!(classified, CoreError::NotFound(path) if path == Path::new("/missing")));
    }

    #[test]
    fn maps_permission_denied() {
        let classified = classify_io(
            Path::new("/locked"),
            Error::from(ErrorKind::PermissionDenied),
        );
        assert!(
            matches!(classified, CoreError::PermissionDenied(path) if path == Path::new("/locked"))
        );
    }

    #[test]
    fn maps_already_exists() {
        let classified = classify_io(Path::new("/taken"), Error::from(ErrorKind::AlreadyExists));
        assert!(
            matches!(classified, CoreError::AlreadyExists(path) if path == Path::new("/taken"))
        );
    }

    #[test]
    fn preserves_other_errors() {
        let classified = classify_io(
            Path::new("/other"),
            Error::new(ErrorKind::InvalidData, "payload"),
        );
        match classified {
            CoreError::Io(error) => {
                assert_eq!(error.kind(), ErrorKind::InvalidData);
                assert!(error.to_string().contains("payload"));
            }
            other => panic!("unexpected classification: {other:?}"),
        }
    }
}
