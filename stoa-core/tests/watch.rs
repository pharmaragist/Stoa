use std::fs;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use stoa_core::api::{Backend, Change, WatchSink};
use stoa_core::local::LocalBackend;

mod common;

fn wait_for(receiver: &Receiver<Change>, needle: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        match receiver.recv_timeout(Duration::from_millis(100)) {
            Ok(change) => {
                if change
                    .path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy() == needle)
                {
                    return true;
                }
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return false,
        }
    }
    false
}

#[test]
fn registering_a_second_watch_replaces_the_first() {
    let temp = tempfile::tempdir().unwrap();
    let first_dir = temp.path().join("first");
    let second_dir = temp.path().join("second");
    fs::create_dir(&first_dir).unwrap();
    fs::create_dir(&second_dir).unwrap();

    let (first_tx, first_rx) = channel::<Change>();
    let (second_tx, second_rx) = channel::<Change>();
    let first_sink: WatchSink = Arc::new(move |change| {
        let _ = first_tx.send(change);
    });
    let second_sink: WatchSink = Arc::new(move |change| {
        let _ = second_tx.send(change);
    });

    let backend = LocalBackend::new();
    let Some(first) = common::call("register first watch", || {
        backend.watch(&first_dir, first_sink)
    }) else {
        return;
    };
    assert!(first.is_ok());
    let Some(second) = common::call("register second watch", || {
        backend.watch(&second_dir, second_sink)
    }) else {
        return;
    };
    assert!(second.is_ok());

    common::write_file(&second_dir.join("two.txt"), b"two");
    assert!(
        wait_for(&second_rx, "two.txt"),
        "second watch did not receive its own change"
    );
    assert!(
        matches!(
            first_rx.recv_timeout(Duration::from_millis(100)),
            Err(RecvTimeoutError::Disconnected)
        ),
        "first watch is still connected after replacement"
    );
}
