//! Command-line argument parsing and subcommand dispatch for `notchi-win`.

use std::path::PathBuf;

use notchi_agents::{resolve_ipc_discovery_path, HookPlatform};
use notchi_ui::OpenCodeModeOverride;

use crate::config::{resolve_effective_data_dir, resolve_effective_ipc_path, AppConfig};
use crate::runtime::{
    default_hook_exe_path, resolve_or_extract_hook_exe, run_doctor, run_headless,
    run_install_hooks_with_ipc, run_test_hook, run_uninstall_hooks, HeadlessOptions,
};

/// Dispatches CLI arguments and returns a process exit code (`0` success, non-zero error).
pub fn run(args: Vec<String>) -> i32 {
    if args.iter().any(|a| a == "--probe-links") {
        return run_probe_links();
    }
    if args.iter().any(|a| a == "-h" || a == "--help") {
        print_usage();
        return 0;
    }

    let mut cli_portable = false;
    let mut filtered = Vec::with_capacity(args.len());
    for arg in args {
        if arg == "--portable" {
            cli_portable = true;
        } else {
            filtered.push(arg);
        }
    }

    match filtered.first().map(String::as_str) {
        None => run_default(cli_portable),
        Some("--headless") => match parse_headless(&filtered[1..], cli_portable) {
            Ok(opts) => match run_headless(opts) {
                Ok(()) => 0,
                Err(err) => {
                    eprintln!("notchi-win headless error: {err}");
                    1
                }
            },
            Err(err) => {
                eprintln!("invalid --headless argument: {err}");
                2
            }
        },
        Some("install-hooks") => run_install_cmd(&filtered[1..], cli_portable),
        Some("uninstall-hooks") => run_uninstall_cmd(&filtered[1..], cli_portable),
        Some("doctor") => run_doctor_cmd(&filtered[1..], cli_portable),
        Some("test-hook") => run_test_hook_cmd(&filtered[1..], cli_portable),
        Some(other) => {
            eprintln!("unknown argument or subcommand: {other}");
            print_usage();
            2
        }
    }
}

fn run_default(cli_portable: bool) -> i32 {
    let (data_dir, portable) = resolve_effective_data_dir(cli_portable);
    #[cfg(windows)]
    {
        let config = AppConfig::load_from_dir(&data_dir);
        match crate::platform::run_gui(data_dir, config, portable) {
            Ok(()) => 0,
            Err(err) => {
                eprintln!("notchi-win gui error: {err}");
                1
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (data_dir, AppConfig::default());
        println!(
            "notchi-win v{} (protocol v{}, portable={portable}): Win32 overlay runs on Windows 10/11.\nUse --headless, install-hooks, uninstall-hooks, doctor, or test-hook on Linux.",
            env!("CARGO_PKG_VERSION"),
            notchi_protocol::PROTOCOL_VERSION
        );
        0
    }
}

fn parse_headless(args: &[String], cli_portable: bool) -> Result<HeadlessOptions, String> {
    let (eff_data_dir, portable) = resolve_effective_data_dir(cli_portable);
    let mut opts = HeadlessOptions {
        ipc_file: resolve_effective_ipc_path(&eff_data_dir, portable),
        data_dir: eff_data_dir,
        ..HeadlessOptions::default()
    };
    let mut ipc_explicit = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--data-dir" => {
                opts.data_dir = PathBuf::from(next_value(args, &mut i, "--data-dir")?);
                if !ipc_explicit {
                    opts.ipc_file = opts.data_dir.join("ipc.json");
                }
            }
            "--ipc-file" => {
                opts.ipc_file = PathBuf::from(next_value(args, &mut i, "--ipc-file")?);
                ipc_explicit = true;
            }
            "--lrclib-base" => {
                opts.lrclib_base = Some(next_value(args, &mut i, "--lrclib-base")?);
            }
            "--sponsorblock-base" => {
                opts.sponsorblock_base = Some(next_value(args, &mut i, "--sponsorblock-base")?);
            }
            "--allow-http-loopback" => opts.allow_http_loopback = true,
            "--ready-file" => {
                opts.ready_file = Some(PathBuf::from(next_value(args, &mut i, "--ready-file")?));
            }
            "--quit-after-ms" => {
                let raw = next_value(args, &mut i, "--quit-after-ms")?;
                opts.quit_after_ms = Some(
                    raw.parse::<u64>()
                        .map_err(|_| format!("invalid --quit-after-ms: {raw}"))?,
                );
            }
            "--enable-antigravity" => opts.antigravity_enabled = true,
            "--disable-antigravity" => opts.antigravity_enabled = false,
            "--enable-opencode" => opts.opencode_enabled = true,
            "--disable-opencode" => opts.opencode_enabled = false,
            "--screen-w-dp" => {
                let raw = next_value(args, &mut i, "--screen-w-dp")?;
                opts.screen_w_dp = raw
                    .parse::<f32>()
                    .map_err(|_| format!("invalid --screen-w-dp: {raw}"))?;
            }
            "--dpi-scale" => {
                let raw = next_value(args, &mut i, "--dpi-scale")?;
                opts.dpi_scale = raw
                    .parse::<f32>()
                    .map_err(|_| format!("invalid --dpi-scale: {raw}"))?;
            }
            "--emotion-remote-consent" => opts.emotion_remote_consent = true,
            other => return Err(format!("unexpected flag '{other}'")),
        }
        i += 1;
    }
    Ok(opts)
}

fn run_install_cmd(args: &[String], cli_portable: bool) -> i32 {
    let (eff_data_dir, portable) = resolve_effective_data_dir(cli_portable);
    let mut hook_exe: Option<PathBuf> = if portable {
        resolve_or_extract_hook_exe(&eff_data_dir)
    } else {
        default_hook_exe_path()
    };
    let mut hook_exe_explicit = false;
    let mut home: Option<PathBuf> = None;
    let mut data_dir: Option<PathBuf> = if portable {
        Some(eff_data_dir.clone())
    } else {
        None
    };
    let mut opencode_config_dir: Option<PathBuf> = None;
    let mut opencode_mode = OpenCodeModeOverride::Auto;
    let mut platform = HookPlatform::current();
    let mut skip_ag = false;
    let mut skip_oc = false;
    let mut force = false;

    let mut i = 0;
    while i < args.len() {
        let parsed = match args[i].as_str() {
            "--hook-exe" => next_value(args, &mut i, "--hook-exe").map(|v| {
                hook_exe = Some(PathBuf::from(v));
                hook_exe_explicit = true;
            }),
            "--home" => next_value(args, &mut i, "--home").map(|v| home = Some(PathBuf::from(v))),
            "--data-dir" => {
                next_value(args, &mut i, "--data-dir").map(|v| data_dir = Some(PathBuf::from(v)))
            }
            "--opencode-config-dir" => next_value(args, &mut i, "--opencode-config-dir")
                .map(|v| opencode_config_dir = Some(PathBuf::from(v))),
            "--opencode-version" => next_value(args, &mut i, "--opencode-version").and_then(|v| {
                match v.to_ascii_lowercase().as_str() {
                    "auto" => {
                        opencode_mode = OpenCodeModeOverride::Auto;
                        Ok(())
                    }
                    "v1" => {
                        opencode_mode = OpenCodeModeOverride::V1;
                        Ok(())
                    }
                    "v2" => {
                        opencode_mode = OpenCodeModeOverride::V2;
                        Ok(())
                    }
                    _ => Err(format!("invalid --opencode-version: {v}")),
                }
            }),
            "--platform" => next_value(args, &mut i, "--platform").and_then(|v| {
                match v.to_ascii_lowercase().as_str() {
                    "windows" => {
                        platform = HookPlatform::Windows;
                        Ok(())
                    }
                    "unix" | "linux" => {
                        platform = HookPlatform::Unix;
                        Ok(())
                    }
                    _ => Err(format!("invalid --platform: {v}")),
                }
            }),
            "--skip-antigravity" => {
                skip_ag = true;
                Ok(())
            }
            "--skip-opencode" => {
                skip_oc = true;
                Ok(())
            }
            "--force" => {
                force = true;
                Ok(())
            }
            other => Err(format!("unexpected flag '{other}'")),
        };
        if let Err(err) = parsed {
            eprintln!("install-hooks error: {err}");
            return 2;
        }
        i += 1;
    }

    if portable && !hook_exe_explicit {
        if let Some(ref dir) = data_dir {
            hook_exe = resolve_or_extract_hook_exe(dir);
        }
    }
    let Some(hook_exe) = hook_exe else {
        eprintln!(
            "install-hooks failed: could not locate sibling notchi-hook executable; pass --hook-exe FILE"
        );
        return 1;
    };
    let custom_ipc = if portable {
        data_dir
            .as_ref()
            .map(|d| resolve_effective_ipc_path(d, true))
    } else {
        None
    };

    match run_install_hooks_with_ipc(
        &hook_exe,
        home.as_deref(),
        data_dir.as_deref(),
        opencode_config_dir.as_deref(),
        opencode_mode,
        platform,
        skip_ag,
        skip_oc,
        force,
        custom_ipc.as_deref(),
    ) {
        Ok(report) => {
            if let Ok(json) = serde_json::to_string_pretty(&report) {
                println!("{json}");
            }
            0
        }
        Err(err) => {
            eprintln!("install-hooks failed: {err}");
            1
        }
    }
}

fn run_uninstall_cmd(args: &[String], cli_portable: bool) -> i32 {
    let (eff_data_dir, portable) = resolve_effective_data_dir(cli_portable);
    let mut home: Option<PathBuf> = None;
    let mut data_dir: Option<PathBuf> = if portable { Some(eff_data_dir) } else { None };
    let mut opencode_config_dir: Option<PathBuf> = None;
    let mut force = false;

    let mut i = 0;
    while i < args.len() {
        let parsed = match args[i].as_str() {
            "--home" => next_value(args, &mut i, "--home").map(|v| home = Some(PathBuf::from(v))),
            "--data-dir" => {
                next_value(args, &mut i, "--data-dir").map(|v| data_dir = Some(PathBuf::from(v)))
            }
            "--opencode-config-dir" => next_value(args, &mut i, "--opencode-config-dir")
                .map(|v| opencode_config_dir = Some(PathBuf::from(v))),
            "--force" => {
                force = true;
                Ok(())
            }
            other => Err(format!("unexpected flag '{other}'")),
        };
        if let Err(err) = parsed {
            eprintln!("uninstall-hooks error: {err}");
            return 2;
        }
        i += 1;
    }

    match run_uninstall_hooks(
        home.as_deref(),
        data_dir.as_deref(),
        opencode_config_dir.as_deref(),
        force,
    ) {
        Ok(report) => {
            if let Ok(json) = serde_json::to_string_pretty(&report) {
                println!("{json}");
            }
            0
        }
        Err(err) => {
            eprintln!("uninstall-hooks failed: {err}");
            1
        }
    }
}

fn run_doctor_cmd(args: &[String], cli_portable: bool) -> i32 {
    let (eff_data_dir, portable) = resolve_effective_data_dir(cli_portable);
    let mut home: Option<PathBuf> = None;
    let mut data_dir: Option<PathBuf> = if portable {
        Some(eff_data_dir.clone())
    } else {
        None
    };
    let mut opencode_config_dir: Option<PathBuf> = None;
    let mut ipc_file: Option<PathBuf> = if portable {
        Some(resolve_effective_ipc_path(&eff_data_dir, true))
    } else {
        None
    };

    let mut i = 0;
    while i < args.len() {
        let parsed = match args[i].as_str() {
            "--home" => next_value(args, &mut i, "--home").map(|v| home = Some(PathBuf::from(v))),
            "--data-dir" => {
                next_value(args, &mut i, "--data-dir").map(|v| data_dir = Some(PathBuf::from(v)))
            }
            "--opencode-config-dir" => next_value(args, &mut i, "--opencode-config-dir")
                .map(|v| opencode_config_dir = Some(PathBuf::from(v))),
            "--ipc-file" => {
                next_value(args, &mut i, "--ipc-file").map(|v| ipc_file = Some(PathBuf::from(v)))
            }
            other => Err(format!("unexpected flag '{other}'")),
        };
        if let Err(err) = parsed {
            eprintln!("doctor error: {err}");
            return 2;
        }
        i += 1;
    }

    match run_doctor(
        home.as_deref(),
        data_dir.as_deref(),
        opencode_config_dir.as_deref(),
        ipc_file.as_deref(),
    ) {
        Ok(report) => {
            if let Ok(json) = serde_json::to_string_pretty(&report) {
                println!("{json}");
            }
            0
        }
        Err(err) => {
            eprintln!("doctor failed: {err}");
            1
        }
    }
}

fn run_test_hook_cmd(args: &[String], cli_portable: bool) -> i32 {
    let (eff_data_dir, portable) = resolve_effective_data_dir(cli_portable);
    let mut hook_exe: Option<PathBuf> = if portable {
        resolve_or_extract_hook_exe(&eff_data_dir)
    } else {
        default_hook_exe_path()
    };
    let mut ipc_file = if portable {
        Some(resolve_effective_ipc_path(&eff_data_dir, true))
    } else {
        resolve_ipc_discovery_path()
    };
    let mut is_stop = false;

    let mut i = 0;
    while i < args.len() {
        let parsed =
            match args[i].as_str() {
                "--hook-exe" => next_value(args, &mut i, "--hook-exe")
                    .map(|v| hook_exe = Some(PathBuf::from(v))),
                "--ipc-file" => next_value(args, &mut i, "--ipc-file")
                    .map(|v| ipc_file = Some(PathBuf::from(v))),
                "--stop" => {
                    is_stop = true;
                    Ok(())
                }
                other => Err(format!("unexpected flag '{other}'")),
            };
        if let Err(err) = parsed {
            eprintln!("test-hook error: {err}");
            return 2;
        }
        i += 1;
    }

    let Some(hook_exe) = hook_exe else {
        eprintln!(
            "test-hook failed: could not locate sibling notchi-hook executable; pass --hook-exe FILE"
        );
        return 1;
    };

    match run_test_hook(&hook_exe, ipc_file.as_deref(), is_stop) {
        Ok(report) => {
            let ok = report
                .get("ok")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            if let Ok(json) = serde_json::to_string_pretty(&report) {
                println!("{json}");
            }
            if ok {
                0
            } else {
                1
            }
        }
        Err(err) => {
            eprintln!("test-hook failed: {err}");
            1
        }
    }
}

fn next_value(args: &[String], idx: &mut usize, flag: &str) -> Result<String, String> {
    let next = *idx + 1;
    let val = args
        .get(next)
        .ok_or_else(|| format!("missing value for {flag}"))?;
    *idx = next;
    Ok(val.clone())
}

fn run_probe_links() -> i32 {
    let roots = notchi_lyrics::probe_net_client().unwrap_or(0);
    let hash = notchi_lyrics::sha256_prefix4("notchi-win");
    let codecs = probe_image_codecs();
    #[cfg(windows)]
    let win_score = crate::platform::dll::probe_windows_link_score();
    #[cfg(not(windows))]
    let win_score = 0usize;
    println!("probe ok roots={roots} hash={hash} codecs={codecs} win={win_score}");
    0
}

fn probe_image_codecs() -> usize {
    use std::io::Cursor;
    let formats = [
        image::ImageFormat::Png,
        image::ImageFormat::Jpeg,
        image::ImageFormat::WebP,
        image::ImageFormat::Bmp,
    ];
    let mut decoded = 0usize;
    for fmt in formats {
        let mut reader = image::ImageReader::with_format(Cursor::new(&[][..]), fmt);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(2048);
        limits.max_image_height = Some(2048);
        limits.max_alloc = Some(16 * 1024 * 1024);
        reader.limits(limits);
        if reader.into_dimensions().is_ok() {
            decoded = decoded.saturating_add(1);
        }
    }
    decoded
}

fn print_usage() {
    println!(
        "Usage:\n  notchi-win [--portable]\n  notchi-win --headless [--portable] [--data-dir DIR] [--ipc-file FILE] [--lrclib-base URL] [--sponsorblock-base URL] [--allow-http-loopback] [--ready-file FILE] [--quit-after-ms N]\n  notchi-win install-hooks [--portable] [--hook-exe FILE] [--home DIR] [--data-dir DIR] [--opencode-config-dir DIR] [--opencode-version auto|v1|v2] [--platform windows|unix]\n  notchi-win uninstall-hooks [--portable] [--home DIR] [--data-dir DIR] [--opencode-config-dir DIR] [--force]\n  notchi-win doctor [--portable] [--home DIR] [--data-dir DIR] [--opencode-config-dir DIR] [--ipc-file FILE]\n  notchi-win test-hook [--portable] [--hook-exe FILE] [--ipc-file FILE] [--stop]\n  notchi-win --probe-links"
    );
}
