//! Runs the real program without a window, for tests and screenshots. Each line of the script is
//! one step: `open path`, `key ctrl+p`, `type text`, `click x y [ctrl]`, `shot file.bmp`, ...

use crate::app::{Action, App, COMMANDS, Msg};
use crate::settings::Settings;
use crate::ui::Mods;
use crate::win::Window;
use anyhow::{Context, Result, bail};
use std::path::Path;
use std::time::{Duration, Instant};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

pub fn run(script: &Path) -> Result<()> {
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let mut settings = Settings::default();
    settings.theme = "dark".into();
    let mut app = App::new(Window::none(), settings, 1.25)?;
    app.resize(1500, 940);
    let folder = script.parent().unwrap_or(Path::new("."));

    for line in std::fs::read_to_string(script)?
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
    {
        let done = step(&mut app, line, folder);
        let dialog = app.modal.as_ref().map(|m| format!("{}: {}", m.title, m.text));
        let toast = app.toast.as_ref().map(|t| &t.0);
        done.with_context(|| format!("in the step: {line}\ndialog: {dialog:?}, message: {toast:?}"))?;
    }

    Ok(())
}

fn step(app: &mut App, line: &str, folder: &Path) -> Result<()> {
    let (word, rest) = line.split_once(' ').unwrap_or((line, ""));

    match word {
        "open" => app.open(&folder.join(rest), None),
        "folder" => app.open_folder(&folder.join(rest)),
        "theme" => {
            app.settings.theme = rest.into();
            app.apply_theme();
        }
        "size" => {
            let (w, h) = pair(rest)?;
            app.resize(w, h);
        }
        "scale" => app.set_scale(rest.parse()?),
        "key" => {
            let (key, mods) = parse_key(rest)?;
            app.key(key, mods);
        }
        "type" => {
            for c in rest.replace("\\s", " ").chars() {
                app.text_input(&c.to_string());
            }
        }
        "paste" => {
            app.window
                .set_clipboard(&rest.replace("\\n", "\n").replace("\\t", "\t"));
            app.run(crate::app::Cmd::Paste);
        }
        // A command by its name in the palette.
        "run" => {
            let cmd = COMMANDS.iter().find(|c| c.1 == rest);
            app.run(cmd.context("no such command")?.0);
        }
        // The answer of GitHub to a user who asked for the newest version.
        "newest" => {
            let release = crate::update::parse(&format!("{rest} {}", "0".repeat(64)));
            let release = release.context("not a version");
            app.proxy.send(Msg::Latest(true, release));
        }
        "right-click" => {
            let (x, y) = pair(rest)?;
            app.right_click(x, y);
        }
        // Chooses in the open context menu.
        "menu" => {
            let menu = app.menu.as_ref().context("no menu is open")?;
            let row = menu.find(rest).context("the menu does not have this")?;
            app.act(Action::MenuRow(row));
        }
        "move" | "click" | "down" | "up" => {
            let parts: Vec<&str> = rest.split(' ').collect();
            let (x, y) = pair(rest)?;
            let has = |name: &str| parts.contains(&name);
            let mods = Mods {
                ctrl: has("ctrl"),
                shift: has("shift"),
                alt: has("alt"),
            };
            app.mouse_move(x, y, mods);

            if word == "click" || word == "down" {
                app.mouse_down(x, y, if has("double") { 2 } else { 1 }, mods);
            }

            if word == "click" || word == "up" {
                app.mouse_up(x, y);
            }
        }
        "wheel" => app.wheel(0.0, rest.parse()?, Mods::default(), false),
        "wait" => settle(app, Duration::from_millis(rest.parse()?))?,
        "settle" => settle(app, Duration::ZERO)?,
        "expect" => {
            let editor = app.editor().context("no editor is open")?;
            let text = editor.buffer.text().replace("\r\n", "\n");
            let wanted = rest.replace("\\n", "\n");

            if text != wanted {
                bail!("the text is {text:?}");
            }
        }
        "write" => {
            let (name, text) = rest.split_once(' ').context("write needs a name and a text")?;
            let path = folder.join(name);
            std::fs::create_dir_all(path.parent().context("no folder")?)?;
            std::fs::write(path, bytes_of(text)?)?;
        }
        "expect-file" => {
            let (name, wanted) = rest
                .split_once(' ')
                .context("expect-file needs a name and a text")?;
            let text = String::from_utf8_lossy(&std::fs::read(folder.join(name))?)
                .replace('\r', "\\r")
                .replace('\n', "\\n");

            if text != wanted {
                bail!("the file has {text:?}");
            }
        }
        // Prints how long the project search takes.
        "search" => {
            app.run(crate::app::Cmd::ProjectSearch);
            let started = Instant::now();

            for c in rest.chars() {
                app.text_input(&c.to_string());
            }

            while app.sidebar.searching {
                app.receive();
                std::thread::sleep(Duration::from_millis(1));
            }

            println!(
                "search {rest}: {} ms, {}",
                started.elapsed().as_millis(),
                app.sidebar.summary()
            );
        }
        "check-disk" => {
            app.check_disk();
            settle(app, Duration::ZERO)?;
        }
        "expect-found" => {
            let summary = app.sidebar.summary();

            if summary != rest {
                bail!("the search says {summary:?}");
            }
        }
        "expect-gone" => {
            if folder.join(rest).exists() {
                bail!("it is still there");
            }
        }
        "expect-title" => {
            let title = app.tab().map(|t| t.title.clone()).unwrap_or_default();

            if title != rest {
                bail!("the active tab is {title:?}");
            }
        }
        "expect-line" => {
            let editor = app.editor().context("no editor is open")?;
            let line = editor.buffer.line_of(editor.buffer.primary().head) + 1;

            if line != rest.parse::<usize>()? {
                bail!("the caret is on line {line}");
            }
        }
        "expect-tabs" => {
            if app.tabs.len() != rest.parse::<usize>()? {
                bail!("{} tabs are open", app.tabs.len());
            }
        }
        // Clicks where the caret was drawn last.
        "click-caret" => {
            let caret = app.ui.caret_rect;
            let (x, y) = (caret.x + 1, caret.y + caret.h / 2);
            app.mouse_move(x, y, Mods::default());
            app.mouse_down(x, y, 1, Mods::default());
            app.mouse_up(x, y);
        }
        "expect-clipboard" => {
            let text = app
                .window
                .clipboard()
                .unwrap_or_default()
                .replace("\r\n", "\n")
                .replace('\n', "\\n")
                .replace('\t', "\\t");

            if text != rest {
                bail!("the clipboard has {text:?}");
            }
        }
        // The title of the dialog that is open, or nothing.
        "expect-question" => {
            let title = app.modal.as_ref().map(|m| m.title.clone()).unwrap_or_default();

            if title != rest {
                bail!("the dialog is {title:?}");
            }
        }
        "expect-toast" => {
            let text = app.toast.as_ref().map(|t| t.0.clone()).unwrap_or_default();

            if text != rest.replace("{version}", env!("CARGO_PKG_VERSION")) {
                bail!("the message is {text:?}");
            }
        }
        "time" => {
            // The time of full frames, without the first one that fills the caches.
            app.render(app.ui.canvas.bounds(), |_, _| {});
            let started = Instant::now();
            const FRAMES: u32 = 100;

            for _ in 0..FRAMES {
                app.render(app.ui.canvas.bounds(), |_, _| {});
            }

            println!(
                "{rest}: {:.2} ms per frame",
                started.elapsed().as_secs_f64() * 1000.0 / FRAMES as f64
            );
        }
        "shot" => {
            settle(app, Duration::ZERO)?;
            write_bitmap(app, &folder.join(rest))?;
        }
        _ => bail!("unknown step"),
    }

    app.receive();
    app.render(app.ui.canvas.bounds(), |_, _| {});

    Ok(())
}

/// Lets background work and animations finish.
fn settle(app: &mut App, time: Duration) -> Result<()> {
    let end = Instant::now() + time;
    let limit = end + Duration::from_secs(30);

    loop {
        // Before the messages are handled: finished work has sent its messages.
        let working = crate::app::is_working();
        let started = crate::app::started_jobs();
        let received = app.receive();
        app.render(app.ui.canvas.bounds(), |_, _| {});
        let now = Instant::now();
        // Neither a message nor the drawing started something new.
        let quiet = !working && !received && started == crate::app::started_jobs();

        if now >= end && quiet && !app.ui.animating {
            return Ok(());
        }

        if now >= limit {
            bail!("still busy after 30 seconds (background work: {working})");
        }

        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The bytes of a text with \\r, \\n and \\xE9.
fn bytes_of(text: &str) -> Result<Vec<u8>> {
    let text = text.replace("\\r", "\r").replace("\\n", "\n");
    let mut parts = text.split("\\x");
    let mut bytes = parts.next().unwrap_or("").as_bytes().to_vec();

    for part in parts {
        let (code, rest) = part.split_at_checked(2).context("a code has two digits")?;
        bytes.push(u8::from_str_radix(code, 16)?);
        bytes.extend_from_slice(rest.as_bytes());
    }

    Ok(bytes)
}

fn pair(text: &str) -> Result<(i32, i32)> {
    let mut parts = text.split(' ');
    let mut next = || {
        parts
            .next()
            .context("a number is missing")?
            .parse::<i32>()
            .context("not a number")
    };

    Ok((next()?, next()?))
}

fn parse_key(text: &str) -> Result<(VIRTUAL_KEY, Mods)> {
    let mut mods = Mods::default();
    let mut key = VK_ESCAPE;

    for part in text.split('+') {
        match part {
            "ctrl" => mods.ctrl = true,
            "shift" => mods.shift = true,
            "alt" => mods.alt = true,
            "enter" => key = VK_RETURN,
            "tab" => key = VK_TAB,
            "esc" => key = VK_ESCAPE,
            "back" => key = VK_BACK,
            "del" => key = VK_DELETE,
            "up" => key = VK_UP,
            "down" => key = VK_DOWN,
            "left" => key = VK_LEFT,
            "right" => key = VK_RIGHT,
            "home" => key = VK_HOME,
            "end" => key = VK_END,
            "pgdn" => key = VK_NEXT,
            "/" => key = VK_OEM_2,
            "\\" => key = VK_OEM_5,
            "menu" => key = VK_APPS,
            f if f.len() > 1 && f.starts_with('f') => key = VIRTUAL_KEY(VK_F1.0 + f[1..].parse::<u16>()? - 1),
            c if c.len() == 1 => key = VIRTUAL_KEY(c.to_ascii_uppercase().as_bytes()[0] as u16),
            _ => bail!("unknown key {part}"),
        }
    }

    Ok((key, mods))
}

fn write_bitmap(app: &mut App, path: &Path) -> Result<()> {
    let bounds = app.ui.canvas.bounds();
    let size = bounds.w as u32 * bounds.h as u32 * 4;
    let mut data = Vec::with_capacity(size as usize + 54);
    data.extend_from_slice(b"BM");
    data.extend((size + 54).to_le_bytes());
    data.extend([0; 4]);
    data.extend(54u32.to_le_bytes());
    data.extend(40u32.to_le_bytes());
    data.extend(bounds.w.to_le_bytes());
    data.extend((-bounds.h).to_le_bytes());
    data.extend(1u16.to_le_bytes());
    data.extend(32u16.to_le_bytes());
    data.extend([0; 24]);
    app.render(bounds, |_, pixels| {
        data.extend(pixels.iter().flat_map(|p| p.to_le_bytes()))
    });
    std::fs::write(path, data)?;

    Ok(())
}
