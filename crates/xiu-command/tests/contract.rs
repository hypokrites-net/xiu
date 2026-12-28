use Rating::{Act, Log, Query};
use xiu_command::{Caller, Command, Context, Output, Rating, RegisterError, Status, Where, check};

struct StandIn(&'static [&'static str], Rating);

impl Command for StandIn {
    fn name(&self) -> &'static [&'static str] {
        self.0
    }
    fn help(&self) -> &'static str {
        "test help line"
    }
    fn usage(&self) -> &'static str {
        // A registered usage begins with the command's own name.
        Box::leak(format!("{} ARG", self.0.join(" ")).into_boxed_str())
    }
    fn rating(&self) -> Rating {
        self.1
    }
    fn runs_on(&self) -> Where {
        Where::UiThread
    }
    fn run(&self, _: &mut dyn Context, _: &[String], _: &mut dyn Output) -> Status {
        Status::Done
    }
}

#[test]
fn an_alpha_is_shown_with_a_letter() {
    let cargo = env!("CARGO_PKG_VERSION");
    let want = match cargo.split_once("-alpha.") {
        Some((numbers, revision)) => format!("{numbers}.{revision}a"),
        None => cargo.replace("-alpha", "a").replace("-beta", "b"),
    };
    assert_eq!(xiu_command::VERSION, want);
}

/// A program that asked Cargo itself would show `1.0.0-alpha`.
#[test]
fn every_program_shows_the_version_from_here() {
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut open = vec![crates];
    let mut asked = Vec::new();
    while let Some(folder) = open.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                open.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                if text.contains(concat!("env!(\"CARGO_PKG_", "VERSION\")")) {
                    let file = path.file_name().unwrap().to_str().unwrap();
                    let of = path.ancestors().find(|p| p.join("Cargo.toml").is_file());
                    let of = of.unwrap().file_name().unwrap().to_str().unwrap();
                    asked.push(format!("{of}/{file}"));
                }
            }
        }
    }
    asked.sort();
    // the emulator's own name for a program that sets none, and tests
    let known = [
        "xiu-command/contract.rs",
        "xiu-command/lib.rs",
        "xiu-package/pins.rs",
        "xiu-term/term.rs",
        "xiu-term/tests.rs",
    ];
    assert_eq!(asked, known);
}

#[test]
fn builtin_names_and_ratings_are_pinned_in_help_order() {
    // Update this pin deliberately when reviewing a new command or a change in who may call it.
    let registry = xiu_command::builtins();
    let listing: Vec<_> = registry
        .help()
        .map(|h| (h.name.join(" "), h.rating))
        .collect();
    assert_eq!(
        listing,
        [
            ("backend".into(), Query),
            ("console".into(), Act),
            ("frames".into(), Act),
            ("help".into(), Query),
            ("mystify".into(), Act),
            ("new-tabs".into(), Act),
            ("opacity".into(), Act),
            ("open".into(), Act),
            ("overlay".into(), Act),
            ("profile".into(), Act),
            ("profile delete".into(), Act),
            ("profile list".into(), Act),
            ("profile new".into(), Act),
            ("profile set".into(), Act),
            ("profile show".into(), Act),
            ("recent".into(), Act),
            ("right-click".into(), Act),
            ("root".into(), Act),
            ("row".into(), Act),
            ("scene".into(), Act),
            ("scheme list".into(), Query),
            ("scheme set".into(), Act),
            ("tab".into(), Act),
            ("times".into(), Act),
            ("title".into(), Act),
            ("version".into(), Query),
        ]
    );
}

#[test]
fn new_commands_do_not_renumber_older_commands_in_audit_records() {
    let mut registry = xiu_command::builtins();
    assert_eq!(registry.audit_id(&["unknown"]), 0);
    assert_eq!(
        registry
            .help()
            .map(|h| registry.audit_id(h.name))
            .collect::<Vec<_>>(),
        [
            1, 22, 26, 2, 3, 24, 20, 12, 4, 13, 18, 14, 17, 16, 15, 25, 23, 21, 19, 9, 5, 6, 11,
            10, 7, 8
        ]
    );
    assert_eq!(
        registry.register(StandIn(&["scene"], Query)),
        Err(RegisterError::DuplicateName)
    );
    registry.register(StandIn(&["a"], Query)).unwrap();
    assert_eq!(registry.audit_id(&["a"]), 27);
    assert_eq!(registry.audit_id(&["frames"]), 26);
    assert_eq!(registry.audit_id(&["right-click"]), 23);
    assert_eq!(registry.audit_id(&["console"]), 22);
    assert_eq!(registry.audit_id(&["root"]), 21);
    assert_eq!(registry.audit_id(&["opacity"]), 20);
    assert_eq!(registry.audit_id(&["row"]), 19);
    assert_eq!(registry.audit_id(&["profile"]), 13);
    assert_eq!(registry.audit_id(&["open"]), 12);
    assert_eq!(registry.audit_id(&["tab"]), 11);
    assert_eq!(registry.audit_id(&["times"]), 10);
    assert_eq!(registry.audit_id(&["scene"]), 9);
}

#[test]
fn lookup_prefers_the_longest_complete_name_and_preserves_arguments() {
    let mut registry = xiu_command::builtins();
    registry.register(StandIn(&["scheme"], Query)).unwrap();
    let args = ["scheme", "set", "Ball scheme", ""].map(str::to_owned);
    let (command, rest) = registry.lookup(&args).unwrap();
    assert_eq!(command.name(), ["scheme", "set"]);
    assert_eq!(rest, ["Ball scheme", ""]);
    let args = ["scheme", "setting"].map(str::to_owned);
    let (command, rest) = registry.lookup(&args).unwrap();
    assert_eq!(command.name(), ["scheme"]);
    assert_eq!(rest, ["setting"]);
    assert!(registry.lookup(&["schemes".into()]).is_none());
    assert!(registry.lookup(&[]).is_none());
    let help = registry.help().next().unwrap();
    assert_eq!(
        (help.help, help.usage),
        (
            "the renderer drawing this shell, and its adapter",
            "backend"
        )
    );
}

#[test]
fn duplicate_keeps_the_original_and_invalid_names_are_refused() {
    let mut registry = xiu_command::builtins();
    assert_eq!(
        registry.register(StandIn(&["scheme", "set"], Query)),
        Err(RegisterError::DuplicateName)
    );
    assert_eq!(
        registry
            .lookup(&["scheme".into(), "set".into()])
            .unwrap()
            .0
            .rating(),
        Act
    );
    for path in [&[][..], &[""], &["scheme set"]] {
        assert_eq!(
            registry.register(StandIn(path, Act)),
            Err(RegisterError::InvalidName)
        );
    }
}

#[test]
fn every_caller_kind_has_the_reviewed_ratings() {
    // The four decision columns are same account, sufficient integrity, same session and admin.
    // Each row gives Query, Act, Log in that order. The OS integrity gate applies to queries too.
    for (
        account_matches,
        integrity_at_least_window,
        same_session,
        window_session_is_admin,
        allowed,
    ) in [
        (false, false, false, false, [false, false, false]),
        (false, false, false, true, [false, false, false]),
        (false, false, true, false, [false, false, false]),
        (false, false, true, true, [false, false, false]),
        (false, true, false, false, [false, false, false]),
        (false, true, false, true, [false, false, false]),
        (false, true, true, false, [false, false, false]),
        (false, true, true, true, [false, false, false]),
        (true, false, false, false, [false, false, false]),
        (true, false, false, true, [false, false, false]),
        (true, false, true, false, [false, false, false]),
        (true, false, true, true, [false, false, false]),
        (true, true, false, false, [true, false, false]),
        (true, true, false, true, [true, false, false]),
        (true, true, true, false, [true, true, false]),
        (true, true, true, true, [true, true, true]),
    ] {
        let caller = Caller {
            account_matches,
            integrity_at_least_window,
            same_session,
            window_session_is_admin,
        };
        assert_eq!(
            [Query, Act, Log].map(|rating| check(rating, caller)),
            allowed,
            "{caller:?}"
        );
    }
}

#[test]
fn context_has_only_presentation_capabilities() {
    let (_, declaration) = include_str!("../src/lib.rs")
        .split_once("pub trait Context")
        .unwrap();
    // The contract uses method declarations and has no supertrait that could grant more access.
    let body = declaration
        .trim_start()
        .strip_prefix('{')
        .unwrap()
        .split_once("\n}")
        .unwrap()
        .0;
    let declarations: String = body
        .lines()
        .map(|line| line.split("//").next().unwrap())
        .collect::<Vec<_>>()
        .join("\n")
        .to_ascii_lowercase();
    for word in ["pty", "screen", "scrollback", "selection", "clipboard"] {
        assert!(!declarations.contains(word), "Context exposes {word}");
    }
}

#[test]
fn status_codes_are_the_cli_exit_codes() {
    for (code, status) in [
        (0, Status::Done),
        (1, Status::Failed),
        (2, Status::Usage),
        (3, Status::NoWindow),
        (4, Status::Refused),
    ] {
        assert_eq!(status.code(), code);
        assert_eq!(Status::try_from(code), Ok(status));
    }
    assert!(Status::try_from(5).is_err());
}
