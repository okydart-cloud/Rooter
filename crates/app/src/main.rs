// No console window beside the program. Only the finished build: panics should be seen while testing.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! `rooter [file]` opens the window; `rooter mcp` is the MCP server for agents.

use rooter_app::app::App;
use rooter_app::{gpu_setup, home, mcp, numpad};
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};

const HELP: &str = "\
Rooter, a light 3D modeller.

  rooter [file]                  open the window; the file is a .rooter, .obj, .stl, .glb or .blend
  rooter mcp                     MCP server on standard input and output; works in the open window
                                 and opens one if there is none
  rooter mcp --headless [file]   the same without a window
  rooter --version
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("mcp") => serve(&args[1..]),
        // Between the server and the window, see `open_window`.
        Some("--detach") => start(&[]).map_err(|e| e.to_string()),
        Some("--help" | "-h" | "/?") => {
            console();
            print!("{HELP}");
            Ok(())
        }
        Some("--version" | "-V") => {
            console();
            println!("rooter {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        file => window(file.map(PathBuf::from)),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            console();
            eprintln!("rooter: {e}");
            ExitCode::FAILURE
        }
    }
}

fn serve(args: &[String]) -> Result<(), String> {
    let (input, output) = (std::io::stdin().lock(), std::io::stdout().lock());
    if args.iter().any(|a| a == "--headless") {
        let file = args.iter().find(|a| !a.starts_with("--")).map(PathBuf::from);
        let mut backend = mcp::Headless::new(file.as_deref())?;
        return mcp::serve(input, output, &mut backend).map_err(|e| e.to_string());
    }
    let mut backend = mcp::Window::new(home(), open_window);
    mcp::serve(input, output, &mut backend).map_err(|e| e.to_string())
}

/// Starts this program again, on its own feet.
fn start(args: &[&str]) -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let make = |flags: u32| {
        let mut c = Command::new(&exe);
        c.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut c, flags);
        #[cfg(not(windows))]
        let _ = flags;
        c
    };
    const DETACHED: u32 = 0x0000_0008;
    const NEW_GROUP: u32 = 0x0000_0200;
    const BREAK_AWAY: u32 = 0x0100_0000;
    // A program that runs in a job which ends all of its members may or may not leave it.
    make(DETACHED | NEW_GROUP | BREAK_AWAY).spawn().or_else(|_| make(DETACHED | NEW_GROUP).spawn())?;
    Ok(())
}

/// Opens the window for an agent. When the agent's program ends, it may end all that descends from
/// it, and the person's work must not go with it. So one that ends at once stands in between.
fn open_window() -> std::io::Result<()> {
    start(&["--detach"])
}

fn window(file: Option<PathBuf>) -> Result<(), String> {
    let home = home();
    let log = home.join("crash.txt");
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let trace = std::backtrace::Backtrace::force_capture();
        let _ = std::fs::write(&log, format!("rooter {}\n{info}\n\n{trace}", env!("CARGO_PKG_VERSION")));
        before(info);
    }));
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Rooter")
            .with_app_id("Rooter")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([860.0, 520.0])
            .with_maximized(true)
            .with_icon(icon()),
        renderer: eframe::Renderer::Wgpu,
        event_loop_builder: Some(Box::new(|b| numpad::watch(b))),
        wgpu_options: egui_wgpu::WgpuConfiguration { wgpu_setup: gpu_setup(), ..Default::default() },
        ..Default::default()
    };
    let make = move |cc: &eframe::CreationContext<'_>| -> Result<Box<dyn eframe::App>, Box<dyn std::error::Error + Send + Sync>> {
        let mut app = App::new(cc);
        app.settle(&cc.egui_ctx, home);
        if let Some(f) = file {
            let f = std::path::absolute(&f).unwrap_or(f);
            if f.extension().is_some_and(|e| e.eq_ignore_ascii_case(rooter_core::file::EXTENSION)) {
                app.open_path(&f);
            } else {
                app.import(&f);
            }
        }
        Ok(Box::new(app))
    };
    let run = std::panic::AssertUnwindSafe(|| eframe::run_native("Rooter", options, Box::new(make)));
    match std::panic::catch_unwind(run) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => {
            let e = format!("The window can't be opened: {e}\n\nRooter needs a graphics card with Vulkan or DirectX 12.");
            tell(&e);
            Err(e)
        }
        Err(_) => {
            tell("Rooter had to stop because of a fault in it. A copy of the scene was kept and is offered when you open it again.");
            Err("panic".into())
        }
    }
}

/// An orange cube.
fn icon() -> egui::IconData {
    const N: u32 = 64;
    let mut rgba = Vec::with_capacity((N * N * 4) as usize);
    for y in 0..N {
        for x in 0..N {
            let (u, v) = ((x as f32 + 0.5) / N as f32 * 2.0 - 1.0, (y as f32 + 0.5) / N as f32 * 2.0 - 1.0);
            // A hexagon with three faces: top, left and right.
            let (u, v) = (u / 0.92, v / 0.96);
            let inside = u.abs() <= 0.87 && u.abs() * 0.577 + v.abs() <= 1.0;
            let color = if v < -u.abs() * 0.577 {
                [255, 176, 92]
            } else if u < 0.0 {
                [236, 138, 56]
            } else {
                [176, 92, 30]
            };
            rgba.extend_from_slice(&if inside { [color[0], color[1], color[2], 255] } else { [0; 4] });
        }
    }
    egui::IconData { rgba, width: N, height: N }
}

/// Says something without a window to say it in.
fn tell(text: &str) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let (text, title) = (wide(text), wide("Rooter"));
        // SAFETY: both are zero-terminated and live until the call returns.
        unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR) };
    }
    #[cfg(not(windows))]
    eprintln!("{text}");
}

/// Lets words appear in the terminal this was started from, which a windowed program has to ask for.
fn console() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
        // SAFETY: takes no pointers. It fails when there is no terminal, and then nothing is needed.
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }
}
