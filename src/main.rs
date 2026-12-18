mod cli;
mod config;
mod constants;
mod doctor;
mod engine;
mod history;
mod theme;
mod tui;
mod update;
#[cfg(windows)]
mod windows;

use clap::Parser;

use crate::cli::{
    render_man_page, resolve_cli_format, run_cli_check_update, run_cli_history, run_cli_test,
    CliArgs, OutputFormat,
};
use crate::config::{load_config, resolve_settings, CliOverrides, THEME_ENV};
use crate::constants::{set_unicode, size_preset_for_mb};
use crate::doctor::run_doctor;
use crate::theme::THEME_ORDER;
use crate::tui::{run_tui, ExplicitPrefs};
use crate::update::UPDATE_INTERVAL_ENV;

#[cfg(test)]
mod tests;

fn main() {
    let args = CliArgs::parse();

    std::process::exit(dispatch(args));
}

fn dispatch(args: CliArgs) -> i32 {
    #[cfg(windows)]
    let _console = windows::ConsoleMode::enable();
    if args.man {
        print!("{}", render_man_page());
        return 0;
    }

    let (config, config_issues) = load_config(None);
    for issue in &config_issues {
        eprintln!("blip: config: {issue}");
    }
    if let Some(ref interval) = config.update_interval {
        if std::env::var_os(UPDATE_INTERVAL_ENV).is_none() {
            std::env::set_var(UPDATE_INTERVAL_ENV, interval);
        }
    }

    let overrides = CliOverrides {
        size: args.size,
        db: args.db.clone(),
        privacy: if args.privacy {
            Some(true)
        } else if args.no_privacy {
            Some(false)
        } else {
            None
        },
        no_color: if args.no_color {
            Some(true)
        } else if args.color {
            Some(false)
        } else {
            None
        },
        unicode: if args.unicode {
            Some(true)
        } else if args.no_unicode {
            Some(false)
        } else {
            None
        },
        theme: args.theme.clone(),
    };

    let settings = resolve_settings(&overrides, &config);
    set_unicode(settings.unicode);

    let preset_idx = size_preset_for_mb(settings.size);

    let as_json = args.json || args.format == Some(OutputFormat::Json);

    if args.doctor {
        let code = run_doctor(
            &settings.db,
            &config,
            &config_issues,
            args.offline,
            as_json,
            settings.no_color,
        );
        return code;
    }

    if args.check_update || args.copy {
        let code = run_cli_check_update(as_json, settings.no_color, &settings.theme, args.copy);
        return code;
    }

    if let Some(limit) = args.history {
        let code = run_cli_history(
            limit,
            settings.privacy,
            &settings.db,
            as_json,
            settings.no_color,
            &settings.theme,
        );
        return code;
    }

    if args.cli || args.simple || args.csv || args.json || args.format.is_some() {
        let format = resolve_cli_format(&args);
        let code = run_cli_test(
            preset_idx,
            settings.privacy,
            !args.no_save,
            &settings.db,
            format,
            settings.no_color,
            &settings.theme,
            !args.no_update_check,
        );
        std::process::exit(code);
    }

    use std::io::IsTerminal;
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        eprintln!("blip: interactive terminal required. Use --cli or --json for redirected I/O.");
        return 2;
    }

    let env_theme = std::env::var(THEME_ENV)
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let explicit = ExplicitPrefs {
        size: overrides.size.is_some() || config.size.is_some(),
        privacy: overrides.privacy.is_some() || config.privacy.is_some(),
        theme: overrides.theme.is_some()
            || THEME_ORDER.contains(&env_theme.as_str())
            || config.theme.is_some(),
    };

    match run_tui(
        settings.db,
        preset_idx,
        settings.privacy,
        settings.no_color,
        settings.theme,
        !args.no_update_check,
        explicit,
    ) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("blip: TUI error: {e}");
            1
        }
    }
}
