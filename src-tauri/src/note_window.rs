pub(crate) fn close_current_note_window(
    caller_label: &str,
    destroy_self: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let valid = caller_label
        .strip_prefix("note-reader-")
        .is_some_and(|suffix| {
            suffix.len() == 24
                && suffix
                    .bytes()
                    .all(|value| value.is_ascii_digit() || matches!(value, b'a'..=b'f'))
        });
    if !valid {
        return Err("仅独立笔记窗口可以关闭自身，请从对应笔记窗口操作。".into());
    }
    destroy_self()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_and_other_callers_cannot_reach_the_destructor() {
        for label in ["main", "settings", "paper-reader-aaaaaaaaaaaaaaaaaaaaaaaa"] {
            let mut calls = 0;
            assert!(close_current_note_window(label, || {
                calls += 1;
                Ok(())
            })
            .is_err());
            assert_eq!(calls, 0, "{label}");
        }
    }

    #[test]
    fn malformed_note_labels_are_rejected_before_destruction() {
        for label in [
            "note-reader-",
            "note-reader-a",
            "note-reader-AAAAAAAAAAAAAAAAAAAAAAAA",
            "note-reader-aaaaaaaaaaaaaaaaaaaaaaag",
            "note-reader-aaaaaaaaaaaaaaaaaaaaaaaa-extra",
            "other-note-reader-aaaaaaaaaaaaaaaaaaaaaaaa",
        ] {
            let mut called = false;
            assert!(close_current_note_window(label, || {
                called = true;
                Ok(())
            })
            .is_err());
            assert!(!called, "{label}");
        }
    }

    #[test]
    fn valid_note_runs_its_own_destructor_once() {
        let mut calls = 0;
        close_current_note_window("note-reader-0123456789abcdef01234567", || {
            calls += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(calls, 1);
    }

    #[test]
    fn native_failure_is_kept_without_retrying() {
        let mut calls = 0;
        let error = close_current_note_window("note-reader-aaaaaaaaaaaaaaaaaaaaaaaa", || {
            calls += 1;
            Err("synthetic native failure".into())
        })
        .unwrap_err();
        assert_eq!(error, "synthetic native failure");
        assert_eq!(calls, 1);
    }
}
