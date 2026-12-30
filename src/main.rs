use std::io::Write;

const USAGE: &str = "Usage: korterm [OPTION...]
Linux terminal emulator with tabs, splits and plugins.

Options:
  --profile <NAME|PATH>  Use a named profile or configuration file
  --toggle               Show or hide the primary window
  --hidden               Start hidden in the tray
  --quit                 Stop the running instance
  --version              Print the version and exit
  --help                 Print this help and exit
";

fn is_known_cli_flag(arg: &str) -> bool {
    matches!(
        arg,
        "--toggle" | "--hidden" | "--quit" | "--version" | "--help" | "-h" | "--"
    ) || arg == "--profile"
        || arg.starts_with("--profile=")
}

fn parse_cli_profile(arguments: &[std::ffi::OsString]) -> Result<Option<String>, &'static str> {
    let mut profile = None;
    let mut iter = arguments.iter();
    while let Some(arg) = iter.next() {
        if arg == "--" {
            break;
        }
        if arg == "--profile" {
            let Some(value) = iter.next() else {
                return Err("missing argument for --profile");
            };
            let Some(text) = value.to_str() else {
                return Err("invalid --profile argument");
            };
            if text.is_empty() || is_known_cli_flag(text) {
                return Err("missing argument for --profile");
            }
            profile = Some(text.to_string());
            continue;
        }
        if let Some(text) = arg.to_str().and_then(|s| s.strip_prefix("--profile=")) {
            if text.is_empty() {
                return Err("missing argument for --profile");
            }
            profile = Some(text.to_string());
        }
    }
    Ok(profile)
}

fn main() -> korterm_ui::ExitCode {
    // A panic in GTK callbacks or a worker thread would otherwise leave no trace: the process
    // ends silently or the window stays open without the thing that crashed.
    std::panic::set_hook(Box::new(|info| {
        let location = match (info.location(), std::thread::current().name()) {
            (Some(place), Some(name)) => format!("{place} (thread {name})"),
            (Some(place), None) => place.to_string(),
            (None, _) => "unknown location".to_string(),
        };
        // One line, without the panic message: it may hold terminal text or a secret.
        let _ = writeln!(
            std::io::stderr().lock(),
            "korterm: internal error at {location}; the affected part was stopped"
        );
    }));

    // Answered before GTK starts: they need no display and no configuration.
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    let version = arguments.iter().any(|argument| argument == "--version");
    let help = arguments
        .iter()
        .any(|argument| argument == "--help" || argument == "-h");
    if version || help {
        let mut out = std::io::stdout().lock();
        if version {
            let _ = writeln!(out, "korterm {}", env!("CARGO_PKG_VERSION"));
        }
        if help {
            let _ = out.write_all(USAGE.as_bytes());
        }
        return korterm_ui::ExitCode::SUCCESS;
    }

    let cli_profile = match parse_cli_profile(&arguments) {
        Ok(profile) => profile,
        Err(err) => {
            eprintln!("korterm: {err}");
            return korterm_ui::ExitCode::FAILURE;
        }
    };

    // No GTK, configuration loaders or worker threads have started yet.
    if let Err(error) = unsafe { korterm_ui::prepare_gl_fallback() } {
        eprintln!("korterm: cannot prepare Mesa EGL fallback: {error}");
        return korterm_ui::ExitCode::FAILURE;
    }

    let config_dir = korterm_ui::config_dir();
    let cwd = std::env::current_dir().ok();
    let (active_profile, settings, extra_profiles) = match korterm_ui::profiles::load_startup(
        config_dir.as_deref(),
        cli_profile.as_deref(),
        cwd.as_deref(),
    ) {
        Ok(loaded) => loaded,
        Err(err) if cli_profile.is_some() => {
            let quit = arguments.iter().any(|arg| arg == "--quit");
            let remote_action = quit
                || arguments
                    .iter()
                    .any(|arg| arg == "--toggle" || arg == "--hidden");
            if remote_action {
                if let Some(raw) = cli_profile.as_deref() {
                    if let Ok(target) = korterm_ui::profiles::parse_cli_target(raw, cwd.as_deref())
                    {
                        if let Some(code) = korterm_ui::forward_profile_action(&target, quit) {
                            return code;
                        }
                    }
                }
            }
            eprintln!("korterm: {err}");
            return korterm_ui::ExitCode::FAILURE;
        }
        Err(err) => {
            eprintln!("korterm: {err}, using defaults");
            (
                korterm_ui::profiles::ActiveProfile {
                    target: korterm_ui::profiles::ProfileTarget::Named(
                        korterm_ui::profiles::DEFAULT_PROFILE.to_string(),
                    ),
                    path: korterm_ui::default_path(),
                    explicit_cli: false,
                },
                korterm_ui::Settings::default(),
                Vec::new(),
            )
        }
    };
    let (themes, warnings) = match config_dir {
        Some(dir) => korterm_ui::load_themes(&dir.join("themes")),
        None => (korterm_ui::Theme::builtin(), Vec::new()),
    };
    for warning in warnings {
        eprintln!("korterm: theme skipped: {warning}");
    }
    korterm_ui::run(active_profile, settings, extra_profiles, &themes)
}

#[cfg(test)]
mod tests {
    use super::parse_cli_profile;
    use std::ffi::OsString;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn parse_cli_profile_handles_forms_errors_and_separator() {
        assert_eq!(parse_cli_profile(&args(&[])), Ok(None));
        assert_eq!(
            parse_cli_profile(&args(&["--profile", "Work"])),
            Ok(Some("Work".into()))
        );
        assert_eq!(
            parse_cli_profile(&args(&["--profile=Test1"])),
            Ok(Some("Test1".into()))
        );
        assert_eq!(
            parse_cli_profile(&args(&["--profile", "./custom.yaml"])),
            Ok(Some("./custom.yaml".into()))
        );
        assert_eq!(
            parse_cli_profile(&args(&["--profile", "A", "--profile=B"])),
            Ok(Some("B".into()))
        );
        assert_eq!(
            parse_cli_profile(&args(&["--", "--profile", "Ignored"])),
            Ok(None)
        );
        assert!(parse_cli_profile(&args(&["--profile"])).is_err());
        assert!(parse_cli_profile(&args(&["--profile="])).is_err());
        assert!(parse_cli_profile(&args(&["--profile", "--quit"])).is_err());
    }
}
