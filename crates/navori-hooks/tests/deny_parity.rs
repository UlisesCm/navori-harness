//! A10: the copy-destination guard decides the same for every spelling of the project path.
//! `copy_dest::verdict` is pure text, so this runs on every host: the Unix `/proj` row is the
//! reference and each Windows form (`C:\proj`, `C:/proj`, `/c/proj`, `\\?\C:\proj`) must match it.

use navori_hooks::hooks::guard_destructive::copy_dest::{CopyDest, Inputs, verdict};

const OWNED: &str = ".claude/hooks/guard.sh\n.claude/settings.json";

/// The verdict of `live` when the project is `root` (also the payload cwd and `PWD`).
fn decide(root: &str, live: &str) -> CopyDest {
    verdict(
        live,
        &Inputs {
            root,
            cwd: root,
            pwd: root,
            owned: OWNED,
        },
    )
}

/// One project spelling and how a path below it reads in that spelling.
struct Form {
    root: &'static str,
    target: &'static str,
}

const FORMS: [Form; 5] = [
    Form {
        root: "/proj",
        target: "/proj/.claude/hooks/guard.sh",
    },
    Form {
        root: r"C:\proj",
        target: r"C:\proj\.claude\hooks\guard.sh",
    },
    Form {
        root: "C:/proj",
        target: "C:/proj/.claude/hooks/guard.sh",
    },
    Form {
        root: "/c/proj",
        target: "/c/proj/.claude/hooks/guard.sh",
    },
    Form {
        root: r"\\?\C:\proj",
        target: r"\\?\C:\proj\.claude\hooks\guard.sh",
    },
];

#[test]
fn deny_parity_a_copy_onto_an_owned_path_is_denied_in_every_path_form() {
    let failures: Vec<&str> = FORMS
        .iter()
        .filter(|form| {
            // Quoted: an unquoted backslash is bash's own escape, never a path separator.
            let live = format!("cp /tmp/x '{}'", form.target);
            decide(form.root, &live) != CopyDest::ManagedRewrite
        })
        .map(|form| form.root)
        .collect();
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn deny_parity_a_relative_destination_is_denied_in_every_path_form() {
    for form in &FORMS {
        assert_eq!(
            decide(form.root, "cp /tmp/x .claude/hooks/guard.sh"),
            CopyDest::ManagedRewrite,
            "{}",
            form.root
        );
    }
}

#[test]
fn deny_parity_a_copy_elsewhere_stays_safe_in_every_path_form() {
    for form in &FORMS {
        assert_eq!(
            decide(form.root, "cp /tmp/x notes.txt"),
            CopyDest::Safe,
            "{}",
            form.root
        );
    }
}

#[test]
fn deny_parity_a_destination_spelled_differently_from_the_root_is_denied() {
    let mixed = [
        ("C:/proj", "/c/proj/.claude/hooks/guard.sh"),
        ("/c/proj", "C:/proj/.claude/hooks/guard.sh"),
        (r"C:\proj", "C:/proj/.claude/hooks/guard.sh"),
        (r"C:\proj", r"\\?\C:\proj\.claude\hooks\guard.sh"),
        ("C:/proj", "c:/PROJ/.claude/hooks/guard.sh"),
    ];
    let failures: Vec<(&str, &str)> = mixed
        .into_iter()
        .filter(|(root, target)| {
            decide(root, &format!("cp /tmp/x '{target}'")) != CopyDest::ManagedRewrite
        })
        .collect();
    assert!(failures.is_empty(), "{failures:?}");
}
