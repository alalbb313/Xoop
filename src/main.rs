#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod app;
mod automation;
mod config;
mod custom;
mod desktop;
mod engine;
mod gesture;
mod i18n;
mod icons;
mod ipc;
mod layout;
#[cfg(target_os = "macos")]
mod material;
mod overlay;
mod platform;
#[cfg(test)]
mod reference_tests;
mod snap;
#[cfg(target_os = "macos")]
mod spaces;
mod touch;
#[cfg_attr(unix, path = "ipc_unix.rs")]
#[cfg_attr(windows, path = "ipc_windows.rs")]
mod transport;
mod update;
#[cfg(target_os = "macos")]
mod wallpaper;
mod workspace;
use anyhow::{Result, bail};
use config::Config;

fn main() -> Result<()> {
    #[cfg(target_os = "macos")]
    if update::installer_helper()? {
        return Ok(());
    }
    #[cfg(target_os = "windows")]
    platform::init_dpi();
    let args: Vec<_> = std::env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    #[cfg(target_os = "macos")]
    if args.is_empty() && app::dmg::prompt_if_installer() {
        return Ok(());
    }
    #[cfg(windows)]
    if !matches!(
        args.as_slice(),
        [] | ["--demo"
            | "--preview"
            | "--login"
            | app::SETTINGS_ARG
            | app::ABOUT_ARG
            | app::TOOLS_ARG
            | update::CHECK_UPDATES_ARG]
    ) {
        use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};

        // CLI only. AttachConsole never creates a console and keeps redirected
        // handles supplied via STARTF_USESTDHANDLES (including the updater's pipe).
        unsafe {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
    match args.as_slice() {
        ["--version" | "-V"] => println!("Xoop {}", env!("CARGO_PKG_VERSION")),
        // Keep the modified renderer's notices accessible in single-file builds, too.
        ["--licenses"] => {
            print!(
                "{}\n{}\n{}",
                include_str!("../LICENSE"),
                include_str!("../vendor/cpui-render/NOTICE"),
                include_str!("../vendor/cpui-render/LICENSE")
            );
            println!(
                "\n{}\n{}\n{}\n{}\n{}",
                include_str!("../assets/windows/capture/NOTICE"),
                include_str!("../assets/windows/capture/LICENSE"),
                include_str!("../assets/windows/rack/art/NOTICE.txt"),
                include_str!("../assets/windows/rack/art/LICENSE"),
                include_str!("../assets/windows/rack/PicRope-LICENSE.txt"),
            );
            #[cfg(xoop_ppocr)]
            println!(
                "\n{}\n{}\n{}",
                include_str!("../vendor/lw-ppocr/LICENSE"),
                include_str!("../vendor/lw-ppocr/THIRD-PARTY-NOTICES.md"),
                include_str!("../assets/windows/ppocr-tiny/LICENSE")
            );
        }
        ["--help" | "help" | "-h"] => println!(
            "Xoop • Rust + CPUI\n  xoop                       设置与窗口管理\n  xoop --demo                试用，不控制窗口或保存设置\n  xoop --preview             显示三秒透明预览\n  xoop list actions|keybinds|radial-menu|screens|windows|gestures|apps|excluded-apps\n  xoop run <action> [--window-id N | --bundle-id APP] [--screen-id N] [--dry-run]\n  xoop xoop://list/actions\n  xoop --standalone list|run ...   跳过常驻进程\n  xoop doctor\n  xoop --licenses\n  xoop --version"
        ),
        ["list" | "run", ..] | ["--standalone", ..] => cli(&args)?,
        [url] if url.starts_with("xoop://") || url.starts_with("loop://") => cli(&args)?,
        ["doctor"] => {
            println!(
                "Xoop {} • {} • {}",
                env!("CARGO_PKG_VERSION"),
                std::env::consts::OS,
                Config::path()?.display()
            );
            Config::load()?;
            println!("显示器数量 {}", platform::screens()?.len());
            #[cfg(target_os = "macos")]
            if let Some(report) = ipc::request(&["doctor"])? {
                print!("{report}");
                return Ok(());
            }
            platform::status()?;
            #[cfg(target_os = "macos")]
            println!("未连接常驻 Xoop，当前命令行进程的窗口接口可用。");
            #[cfg(not(target_os = "macos"))]
            println!("窗口接口可用");
        }
        [] => app::launch(Config::load()?, app::Launch::Normal),
        #[cfg(windows)]
        [app::SETTINGS_ARG] => app::launch(Config::load()?, app::Launch::Normal),
        #[cfg(windows)]
        [app::ABOUT_ARG] => app::launch(Config::load()?, app::Launch::About),
        #[cfg(windows)]
        [app::TOOLS_ARG] => app::launch(Config::load()?, app::Launch::DesktopTools),
        #[cfg(windows)]
        [update::CHECK_UPDATES_ARG] => app::launch(Config::load()?, app::Launch::CheckUpdates),
        ["--demo"] => app::launch(Config::load()?, app::Launch::Demo),
        #[cfg(not(target_os = "macos"))]
        ["--login"] => app::launch(Config::load()?, app::Launch::Login),
        ["--preview"] => app::preview_only(Config::load()?)?,
        _ => bail!("未知命令，可执行 xoop help"),
    }
    Ok(())
}

fn cli(args: &[&str]) -> Result<()> {
    let args = if let Some(tail) = args.strip_prefix(&["--standalone"]) {
        tail
    } else if let Some(output) = ipc::request(args)? {
        print!("{output}");
        return Ok(());
    } else {
        args
    };
    print!("{}", automation::execute(&Config::load()?, None, args)?);
    Ok(())
}
