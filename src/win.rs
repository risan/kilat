//! The Windows side: the window with its messages, the clipboard, dialogs and image decoding.

use crate::app::{App, Msg, Proxy};
use crate::settings::{self, Settings};
use crate::ui::{Cursor, Mods};
use kilat_core::canvas::{Image, Rect};
use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::Ime::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, PCWSTR, Result, w};

const CLASS: PCWSTR = w!("KilatWindow");
const WM_WAKE: u32 = WM_APP + 1;
const TIMER_BLINK: usize = 1;
const TIMER_TOAST: usize = 2;
const TIMER_DRAG: usize = 3;
const TIMER_TIP: usize = 4;
/// Marks a WM_COPYDATA message with paths from a second start of Kilat.
const COPY_PATHS: usize = 0x4B49_4C41;

/// A handle to the window that every part of the program can hold. A null handle, used by
/// scripts, ignores everything that needs a real window.
#[derive(Clone, Copy)]
pub struct Window {
    hwnd: isize,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    /// The clipboard of scripts, so that tests never touch the real one.
    static SCRIPT_CLIPBOARD: RefCell<String> = const { RefCell::new(String::new()) };
    /// For messages that arrive while the state is in use.
    static PROXY: RefCell<Option<Proxy>> = const { RefCell::new(None) };
    static CLICKS: Cell<(u32, u32, i32, i32)> = const { Cell::new((0, 0, 0, 0)) };
    static HIGH_SURROGATE: Cell<Option<u16>> = const { Cell::new(None) };
    static BLINKS: Cell<u32> = const { Cell::new(0) };
}

impl Window {
    /// For the script mode, which has no window.
    #[cfg(feature = "script")]
    pub fn none() -> Self {
        Self { hwnd: 0 }
    }

    pub fn is_script(&self) -> bool {
        self.hwnd == 0
    }

    fn handle(&self) -> Option<HWND> {
        (self.hwnd != 0).then_some(HWND(self.hwnd as *mut _))
    }

    pub fn redraw(&self, rect: Option<Rect>) {
        if let Some(hwnd) = self.handle() {
            let rect = rect.map(|r| RECT {
                left: r.x,
                top: r.y,
                right: r.right(),
                bottom: r.bottom(),
            });
            let _ = unsafe { InvalidateRect(Some(hwnd), rect.as_ref().map(|r| r as *const _), false) };
        }
    }

    /// Asks the window to look at finished background work. Works from any thread.
    pub fn wake(&self) {
        if let Some(hwnd) = self.handle() {
            let _ = unsafe { PostMessageW(Some(hwnd), WM_WAKE, WPARAM(0), LPARAM(0)) };
        }
    }

    pub fn set_title(&self, name: Option<&str>) {
        if let Some(hwnd) = self.handle() {
            let title = name.map_or("Kilat".to_owned(), |n| format!("{n} - Kilat"));
            let _ = unsafe { SetWindowTextW(hwnd, &HSTRING::from(title)) };
        }
    }

    pub fn set_dark(&self, dark: bool) {
        if let Some(hwnd) = self.handle() {
            let on = BOOL::from(dark);
            let size = size_of::<BOOL>() as u32;
            let _ = unsafe {
                DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const _ as _, size)
            };
        }
    }

    pub fn minimize(&self) {
        self.show(SW_MINIMIZE);
    }

    pub fn toggle_maximize(&self) {
        if let Some(hwnd) = self.handle() {
            let zoomed = unsafe { IsZoomed(hwnd) }.as_bool();
            self.show(if zoomed { SW_RESTORE } else { SW_MAXIMIZE });
        }
    }

    fn show(&self, command: SHOW_WINDOW_CMD) {
        if let Some(hwnd) = self.handle() {
            // Posted, because the change of size needs the state that is in use right now.
            let _ = unsafe { ShowWindowAsync(hwnd, command) };
        }
    }

    pub fn close(&self) {
        if let Some(hwnd) = self.handle() {
            let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
    }

    pub fn bring_to_front(&self) {
        if let Some(hwnd) = self.handle() {
            unsafe {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindowAsync(hwnd, SW_RESTORE);
                }

                let _ = SetForegroundWindow(hwnd);
            }
        }
    }

    pub fn restart_blink(&self) {
        BLINKS.set(0);

        if let Some(hwnd) = self.handle() {
            let time = match unsafe { GetCaretBlinkTime() } {
                // The user switched blinking off.
                0 | u32::MAX => return,
                time => time,
            };
            unsafe { SetTimer(Some(hwnd), TIMER_BLINK, time, None) };
        }
    }

    /// Counts the time until the thing under the mouse is explained, or stops that.
    pub fn set_tip_timer(&self, on: bool) {
        if let Some(hwnd) = self.handle() {
            unsafe {
                if on {
                    SetTimer(Some(hwnd), TIMER_TIP, 500, None);
                } else {
                    let _ = KillTimer(Some(hwnd), TIMER_TIP);
                }
            }
        }
    }

    pub fn set_toast_timer(&self) {
        if let Some(hwnd) = self.handle() {
            unsafe { SetTimer(Some(hwnd), TIMER_TOAST, 3600, None) };
        }
    }

    /// False when the text did not get there, mostly because another program uses the clipboard.
    /// The clipboard ends a text at its first NUL character, so such a text is refused.
    pub fn set_clipboard(&self, text: &str) -> bool {
        if text.is_empty() {
            return true;
        }

        if text.contains('\0') {
            return false;
        }

        let Some(hwnd) = self.handle() else {
            SCRIPT_CLIPBOARD.set(text.to_owned());
            return true;
        };

        let units: Vec<u16> = text.encode_utf16().chain([0]).collect();

        unsafe {
            let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2) else {
                return false;
            };
            let target = GlobalLock(memory) as *mut u16;
            let mut done = false;

            if !target.is_null() {
                std::ptr::copy_nonoverlapping(units.as_ptr(), target, units.len());
                let _ = GlobalUnlock(memory);

                if open_clipboard(hwnd) {
                    let _ = EmptyClipboard();
                    done = SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(memory.0))).is_ok();
                    let _ = CloseClipboard();
                }
            }

            // After a success the memory belongs to Windows.
            if !done {
                let _ = GlobalFree(Some(memory));
            }

            done
        }
    }

    /// None when the clipboard holds no text.
    pub fn clipboard(&self) -> Option<String> {
        let Some(hwnd) = self.handle() else {
            return Some(SCRIPT_CLIPBOARD.with_borrow(String::clone));
        };

        unsafe {
            if !open_clipboard(hwnd) {
                return None;
            }

            let text = GetClipboardData(CF_UNICODETEXT.0 as u32).ok().and_then(|data| {
                let memory = HGLOBAL(data.0);
                let source = GlobalLock(memory) as *const u16;

                if source.is_null() {
                    return None;
                }

                let units = std::slice::from_raw_parts(source, GlobalSize(memory) / 2);
                let end = units.iter().position(|u| *u == 0).unwrap_or(units.len());
                let text = String::from_utf16_lossy(&units[..end]);
                let _ = GlobalUnlock(memory);

                Some(text)
            });
            let _ = CloseClipboard();

            text
        }
    }

    pub fn open_dialog(&self, folder: Option<&Path>) -> Vec<PathBuf> {
        self.dialog(folder, FOS_ALLOWMULTISELECT | FOS_FILEMUSTEXIST)
            .unwrap_or_default()
    }

    pub fn folder_dialog(&self, folder: Option<&Path>) -> Option<PathBuf> {
        self.dialog(folder, FOS_PICKFOLDERS).ok()?.into_iter().next()
    }

    fn dialog(&self, folder: Option<&Path>, options: FILEOPENDIALOGOPTIONS) -> Result<Vec<PathBuf>> {
        let Some(hwnd) = self.handle() else {
            return Ok(Vec::new());
        };

        unsafe {
            let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            dialog.SetOptions(dialog.GetOptions()? | options | FOS_FORCEFILESYSTEM)?;

            if let Some(folder) = folder {
                let _ = SHCreateItemFromParsingName(&HSTRING::from(folder), None)
                    .and_then(|i: IShellItem| dialog.SetFolder(&i));
            }

            let shown = dialog.Show(Some(hwnd));
            // While the dialog was open, messages about finished work had no effect.
            self.wake();
            shown?;
            let items = dialog.GetResults()?;

            (0..items.GetCount()?)
                .map(|i| item_path(&items.GetItemAt(i)?))
                .collect()
        }
    }

    pub fn save_dialog(&self, folder: Option<&Path>, name: &str) -> Option<PathBuf> {
        let hwnd = self.handle()?;

        unsafe {
            let dialog: IFileSaveDialog =
                CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let filter = COMDLG_FILTERSPEC {
                pszName: w!("All files"),
                pszSpec: w!("*.*"),
            };
            let _ = dialog.SetFileTypes(&[filter]);
            let _ = dialog.SetFileName(&HSTRING::from(name));

            if let Some(folder) = folder {
                let _ = SHCreateItemFromParsingName(&HSTRING::from(folder), None)
                    .and_then(|i: IShellItem| dialog.SetFolder(&i));
            }

            let shown = dialog.Show(Some(hwnd));
            self.wake();
            shown.ok()?;

            item_path(&dialog.GetResult().ok()?).ok()
        }
    }

    pub fn show_in_explorer(&self, path: &Path) {
        if self.handle().is_none() {
            return;
        }

        unsafe {
            let mut list = std::ptr::null_mut();

            if SHParseDisplayName(&HSTRING::from(path), None, &mut list, 0, None).is_ok() {
                let _ = SHOpenFolderAndSelectItems(list, None, 0);
                CoTaskMemFree(Some(list as _));
            }
        }
    }

    /// Network and WSL folders have no Recycle Bin.
    pub fn can_recycle(path: &Path) -> bool {
        !path.as_os_str().encode_wide().take(2).eq([b'\\' as u16; 2])
    }

    /// Moves a file or folder to the Recycle Bin, or deletes it where there is none. Works from any thread.
    pub fn delete(&self, path: &Path) -> anyhow::Result<()> {
        // Tests leave nothing in the Recycle Bin.
        if self.is_script() || !Self::can_recycle(path) {
            if std::fs::symlink_metadata(path)?.is_dir() {
                std::fs::remove_dir_all(path)?;
            } else {
                std::fs::remove_file(path)?;
            }

            return Ok(());
        }

        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let work: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
            // Windows itself asks when it cannot use the Recycle Bin, for example on a USB stick.
            let flags = FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOF_SILENT;
            work.SetOperationFlags(flags)?;

            if let Some(hwnd) = self.handle() {
                work.SetOwnerWindow(hwnd)?;
            }

            let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
            work.DeleteItem(&item, None)?;
            work.PerformOperations()?;
            anyhow::ensure!(!work.GetAnyOperationsAborted()?.as_bool(), "Windows stopped it.");
        }

        Ok(())
    }

    /// Opens a web or mail link. Links to programs and files in a document are ignored.
    pub fn open_link(&self, link: &str) {
        let lower = link.to_ascii_lowercase();
        let safe = ["http://", "https://", "mailto:"]
            .iter()
            .any(|s| lower.starts_with(s));

        if let Some(hwnd) = self.handle().filter(|_| safe) {
            let link = HSTRING::from(link);
            unsafe { ShellExecuteW(Some(hwnd), w!("open"), &link, None, None, SW_SHOWNORMAL) };
        }
    }
}

/// Clipboard managers hold the clipboard for a moment after each change.
unsafe fn open_clipboard(hwnd: HWND) -> bool {
    (0..10).any(|_| {
        let open = unsafe { OpenClipboard(Some(hwnd)) }.is_ok();

        if !open {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        open
    })
}

unsafe fn item_path(item: &IShellItem) -> Result<PathBuf> {
    unsafe {
        let name = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = PathBuf::from(name.to_string().unwrap_or_default());
        CoTaskMemFree(Some(name.0 as _));

        Ok(path)
    }
}

pub fn system_is_dark() -> bool {
    let mut value = 1u32;
    let mut size = 4;
    let key = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut _ as _),
            Some(&mut size),
        )
    };

    result.is_ok() && value == 0
}

/// Decodes a picture with the codecs of Windows, scaled to the given size.
pub fn decode_image(bytes: &[u8], width: i32, height: i32) -> Option<Image> {
    const LIMIT: i32 = 8000;

    if !(1..=LIMIT).contains(&width) || !(1..=LIMIT).contains(&height) {
        return None;
    }

    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = factory.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = factory
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let scaler = factory.CreateBitmapScaler().ok()?;
        scaler
            .Initialize(
                &frame,
                width as u32,
                height as u32,
                WICBitmapInterpolationModeFant,
            )
            .ok()?;
        let converter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &scaler,
                &GUID_WICPixelFormat32bppBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
        let mut data = vec![0u8; (width * height * 4) as usize];
        converter
            .CopyPixels(std::ptr::null(), width as u32 * 4, &mut data)
            .ok()?;
        let pixels = data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| u32::from_le_bytes(*p))
            .collect();

        Some(Image {
            width,
            height,
            pixels,
        })
    }
}

fn mods() -> Mods {
    let down = |key: VIRTUAL_KEY| unsafe { GetKeyState(key.0 as i32) } < 0;
    // AltGr arrives as Ctrl+Alt, but it types characters.
    let altgr = down(VK_RMENU) && down(VK_LCONTROL);

    Mods {
        ctrl: down(VK_CONTROL) && !altgr,
        shift: down(VK_SHIFT),
        alt: down(VK_MENU) && !altgr,
    }
}

fn point(lparam: LPARAM) -> (i32, i32) {
    (lparam.0 as i16 as i32, (lparam.0 >> 16) as i16 as i32)
}

pub fn sha256(bytes: &[u8]) -> Result<String> {
    let mut hash = [0; 32];
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, bytes, &mut hash) }.ok()?;

    Ok(hash.iter().map(|b| format!("{b:02x}")).collect())
}

/// Gives the paths to a running Kilat. True when there is one.
pub fn hand_over(paths: &[PathBuf]) -> bool {
    unsafe {
        let Ok(hwnd) = FindWindowW(CLASS, None) else {
            return false;
        };

        // As Windows writes them, each with a zero behind it.
        let units: Vec<u16> = paths
            .iter()
            .flat_map(|p| p.as_os_str().encode_wide().chain([0]))
            .collect();
        let data = COPYDATASTRUCT {
            dwData: COPY_PATHS,
            cbData: units.len() as u32 * 2,
            lpData: units.as_ptr() as *mut _,
        };
        let mut process = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut process));
        // Without this the running window may not come to the front.
        let _ = AllowSetForegroundWindow(process);
        let mut result = 0;
        let flags = SMTO_ABORTIFHUNG;
        let sent = SendMessageTimeoutW(
            hwnd,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM(&data as *const _ as isize),
            flags,
            3000,
            Some(&mut result),
        );

        sent.0 != 0 && result == 1
    }
}

/// Opens the window and runs until it is closed.
pub fn run(settings: Settings, paths: Vec<PathBuf>) -> anyhow::Result<()> {
    unsafe {
        // Dialogs, dropping files and picture codecs need COM.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hIcon: LoadIconW(Some(instance), PCWSTR(1 as _)).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&class);

        let place = settings.window.filter(|w| {
            let rect = RECT {
                left: w[0],
                top: w[1],
                right: w[0] + w[2],
                bottom: w[1] + w[3],
            };
            w[2] > 200 && w[3] > 150 && !MonitorFromRect(&rect, MONITOR_DEFAULTTONULL).is_invalid()
        });
        let [x, y, w, h, maximized] = place.unwrap_or([CW_USEDEFAULT, CW_USEDEFAULT, 1360, 860, 0]);
        let hwnd = CreateWindowExW(
            WS_EX_ACCEPTFILES,
            CLASS,
            w!("Kilat"),
            WS_OVERLAPPEDWINDOW,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(instance),
            None,
        )?;
        let margins = MARGINS {
            cyTopHeight: 1,
            ..Default::default()
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
        let scale = GetDpiForWindow(hwnd) as f32 / 96.0;

        if place.is_none() {
            let (w, h) = ((1360.0 * scale) as i32, (860.0 * scale) as i32);
            let _ = SetWindowPos(hwnd, None, 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        }

        let mut app = App::new(
            Window {
                hwnd: hwnd.0 as isize,
            },
            settings,
            scale,
        )?;
        start(&mut app, paths);
        PROXY.set(Some(app.proxy.clone()));
        APP.set(Some(app));
        resized(hwnd);
        // The frame changed while the window had no content yet.
        let flags = SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, flags);
        let _ = ShowWindow(
            hwnd,
            if maximized == 1 {
                SW_SHOWMAXIMIZED
            } else {
                SW_SHOWNORMAL
            },
        );
        let _ = UpdateWindow(hwnd);
        with_app(|app| {
            app.window.restart_blink();
            app.check_for_update(false);
        });
        std::thread::spawn(crate::update::clean_up);

        message_loop(hwnd);
        crate::update::stop();

        if let Some(exe) = with_app(|app| app.restart.take().filter(|_| app.restarts)).flatten() {
            // Another window may still be open, and it is the old version.
            std::process::Command::new(exe).arg("--new-window").spawn()?;
        }
    }

    Ok(())
}

/// Opens the given files, or what was open the last time.
pub fn start(app: &mut App, paths: Vec<PathBuf>) {
    let (folder, files, active) = (
        app.settings.folder.clone(),
        app.settings.files.clone(),
        app.settings.active,
    );
    let sidebar = app.settings.sidebar;

    if let Some(folder) = folder.filter(|f| f.is_dir() && !paths.iter().any(|p| p.is_dir())) {
        app.open_folder(&folder);
        app.settings.sidebar = sidebar;
    }

    if paths.is_empty() {
        for file in files.iter().filter(|f| f.is_file()) {
            app.add_waiting_tab(file.clone());
        }

        app.select_tab(active);
    }

    for path in paths {
        app.open_argument(&path);
    }
}

unsafe fn message_loop(hwnd: HWND) {
    let mut msg = MSG::default();

    unsafe {
        loop {
            let animating = with_app(|app| app.ui.animating).unwrap_or(false) && !IsIconic(hwnd).as_bool();

            if animating {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        return;
                    }

                    dispatch(&msg);
                }

                let _ = InvalidateRect(Some(hwnd), None, false);
                let _ = UpdateWindow(hwnd);
                // Waits for the next frame of the screen.
                let _ = DwmFlush();
                continue;
            }

            if !GetMessageW(&mut msg, None, 0, 0).as_bool() {
                return;
            }

            dispatch(&msg);
        }
    }
}

/// What the window answers to a key that it used.
const KEY_USED: LRESULT = LRESULT(1);

/// Keys go to the window first. Only those that it does not use become characters.
unsafe fn dispatch(msg: &MSG) {
    let is_key = matches!(msg.message, WM_KEYDOWN | WM_SYSKEYDOWN);

    unsafe {
        if DispatchMessageW(msg) != KEY_USED || !is_key {
            let _ = TranslateMessage(msg);
        }
    }
}

/// Runs `f` with the state. None when the state is in use, which happens for messages that
/// Windows sends in the middle of a call, for example while a file dialog is open.
fn with_app<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|app| app.try_borrow_mut().ok().and_then(|mut app| app.as_mut().map(f)))
}

fn resized(hwnd: HWND) {
    let mut rect = RECT::default();
    let _ = unsafe { GetClientRect(hwnd, &mut rect) };
    let maximized = unsafe { IsZoomed(hwnd) }.as_bool();
    with_app(|app| {
        app.maximized = maximized;
        app.resize(rect.right, rect.bottom);
    });
}

fn paint(hwnd: HWND) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        let r = ps.rcPaint;
        let clip = Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top);

        with_app(|app| {
            app.render(clip.intersect(app.ui.canvas.bounds()), |band, pixels| {
                let info = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: band.w,
                        // Negative: the first row is at the top.
                        biHeight: -band.h,
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                SetDIBitsToDevice(
                    dc,
                    clip.x,
                    band.y,
                    clip.w as u32,
                    band.h as u32,
                    clip.x,
                    0,
                    0,
                    band.h as u32,
                    pixels.as_ptr() as _,
                    &info,
                    DIB_RGB_COLORS,
                );
            });
        });

        let _ = EndPaint(hwnd, &ps);
    }
}

fn frame_padding(hwnd: HWND) -> i32 {
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
    }
}

fn hit_test(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let default = DefWindowProcW(hwnd, WM_NCHITTEST, wparam, lparam);

        if default.0 != HTCLIENT as isize {
            return default;
        }

        let (x, y) = point(lparam);
        let mut at = POINT { x, y };
        let _ = ScreenToClient(hwnd, &mut at);

        if !IsZoomed(hwnd).as_bool() && at.y < frame_padding(hwnd) / 2 {
            return LRESULT(HTTOP as isize);
        }

        let hit = with_app(|app| {
            if app.is_maximize_button(at.x, at.y) {
                // Windows 11 shows its window layouts over this one.
                HTMAXBUTTON
            } else if app.is_caption(at.x, at.y) {
                HTCAPTION
            } else {
                HTCLIENT
            }
        });

        LRESULT(hit.unwrap_or(HTCLIENT) as isize)
    }
}

extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let result = catch_unwind(AssertUnwindSafe(|| handle(hwnd, msg, wparam, lparam)));

    result.unwrap_or_else(|_| {
        crashed(hwnd);
        LRESULT(0)
    })
}

/// A bug must not cost the user their text: it is written to a folder before the program ends.
fn crashed(hwnd: HWND) {
    let folder = settings::folder().join("recovered");
    let (files, failed) = APP
        .with(|app| {
            let app = app.try_borrow().ok()?;
            let app = app.as_ref()?;

            catch_unwind(AssertUnwindSafe(|| app.rescue(&folder))).ok()
        })
        .unwrap_or_else(|| (Vec::new(), vec!["(unknown)".to_owned()]));
    let mut text = "Kilat has to close because of an error in the program.".to_owned();

    if !files.is_empty() {
        text.push_str(&format!("\n\nYour unsaved text is in:\n{}", folder.display()));
    }

    if !failed.is_empty() {
        text.push_str(&format!("\n\nThis could not be kept:\n{}", failed.join("\n")));
    }

    let text = HSTRING::from(text);

    unsafe {
        MessageBoxW(Some(hwnd), &text, w!("Kilat"), MB_OK | MB_ICONERROR);
        std::process::exit(1);
    }
}

fn handle(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let default = || unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    let done = LRESULT(0);

    match msg {
        WM_PAINT => {
            paint(hwnd);
            done
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_NCCALCSIZE if wparam.0 != 0 => unsafe {
            // Removes the title bar of Windows but keeps the borders for resizing.
            let params = &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS);
            let top = params.rgrc[0].top;
            let result = default();

            if result.0 != 0 {
                return result;
            }

            params.rgrc[0].top = top;

            if IsZoomed(hwnd).as_bool() {
                params.rgrc[0].top += frame_padding(hwnd);
            }

            done
        },
        WM_NCHITTEST => hit_test(hwnd, wparam, lparam),
        WM_NCMOUSEMOVE if wparam.0 == HTMAXBUTTON as usize => {
            let mut at = POINT {
                x: point(lparam).0,
                y: point(lparam).1,
            };
            let _ = unsafe { ScreenToClient(hwnd, &mut at) };
            with_app(|app| app.mouse_move(at.x, at.y, Mods::default()));
            done
        }
        WM_NCMOUSELEAVE => {
            with_app(|app| app.mouse_leave());
            default()
        }
        WM_NCLBUTTONDOWN if wparam.0 == HTMAXBUTTON as usize => done,
        WM_NCLBUTTONUP if wparam.0 == HTMAXBUTTON as usize => {
            with_app(|app| app.window.toggle_maximize());
            done
        }
        WM_SIZE => {
            if wparam.0 != SIZE_MINIMIZED as usize {
                resized(hwnd);
            }

            done
        }
        WM_GETMINMAXINFO => unsafe {
            let info = &mut *(lparam.0 as *mut MINMAXINFO);
            info.ptMinTrackSize = POINT { x: 480, y: 320 };
            done
        },
        WM_DPICHANGED => unsafe {
            let r = *(lparam.0 as *const RECT);
            with_app(|app| app.set_scale((wparam.0 & 0xFFFF) as f32 / 96.0));
            let flags = SWP_NOZORDER | SWP_NOACTIVATE;
            let _ = SetWindowPos(
                hwnd,
                None,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                flags,
            );
            done
        },
        WM_SETTINGCHANGE => {
            with_app(|app| app.apply_theme());
            default()
        }
        WM_WAKE => {
            with_app(|app| app.receive());
            done
        }
        WM_TIMER => {
            timer(hwnd, wparam.0);
            done
        }
        WM_SETFOCUS | WM_KILLFOCUS => {
            with_app(|app| {
                app.ui.focused = msg == WM_SETFOCUS;
                app.ui.caret_on = true;
                app.redraw();
            });
            done
        }
        WM_ACTIVATEAPP => {
            if wparam.0 != 0 {
                with_app(|app| {
                    app.check_disk();
                    app.check_for_update(false);
                });
            }

            done
        }
        WM_SETCURSOR if lparam.0 & 0xFFFF == HTCLIENT as isize => {
            let cursor = with_app(|app| app.cursor()).unwrap_or(Cursor::Arrow);
            let name = match cursor {
                Cursor::Arrow => IDC_ARROW,
                Cursor::Hand => IDC_HAND,
                Cursor::Text => IDC_IBEAM,
                Cursor::SizeH => IDC_SIZEWE,
            };

            unsafe {
                SetCursor(LoadCursorW(None, name).ok());
            }

            LRESULT(1)
        }
        WM_MOUSEMOVE => {
            let (x, y) = point(lparam);
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            let _ = unsafe { TrackMouseEvent(&mut track) };
            with_app(|app| app.mouse_move(x, y, mods()));
            done
        }
        WM_MOUSELEAVE => {
            with_app(|app| {
                if !app.is_dragging() {
                    app.mouse_leave();
                }
            });
            done
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let (x, y) = point(lparam);
            let clicks = count_clicks(x, y);

            unsafe {
                SetCapture(hwnd);
                SetTimer(Some(hwnd), TIMER_DRAG, 40, None);
            }

            with_app(|app| app.mouse_down(x, y, clicks, mods()));
            done
        }
        WM_LBUTTONUP => {
            let (x, y) = point(lparam);

            unsafe {
                let _ = ReleaseCapture();
                let _ = KillTimer(Some(hwnd), TIMER_DRAG);
            }

            with_app(|app| app.mouse_up(x, y));
            done
        }
        WM_RBUTTONUP => {
            let (x, y) = point(lparam);
            with_app(|app| app.right_click(x, y));
            done
        }
        WM_MBUTTONUP => {
            let (x, y) = point(lparam);
            with_app(|app| app.middle_click(x, y));
            done
        }
        WM_XBUTTONUP => {
            let forward = wparam.0 >> 16 & 0xFFFF == 2;
            let cmd = if forward {
                crate::app::Cmd::Forward
            } else {
                crate::app::Cmd::Back
            };
            with_app(|app| app.run(cmd));
            LRESULT(1)
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            wheel(msg, wparam);
            done
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let used = with_app(|app| app.key(VIRTUAL_KEY(wparam.0 as u16), mods())).unwrap_or(false);

            if used {
                return KEY_USED;
            }

            default()
        }
        // Alt alone would open the hidden window menu, which then swallows the next key.
        WM_SYSCOMMAND if wparam.0 & 0xFFF0 == SC_KEYMENU as usize && lparam.0 == 0 => done,
        WM_KEYUP => {
            if wparam.0 == VK_CONTROL.0 as usize {
                with_app(|app| app.update_link(false));
            }

            default()
        }
        WM_CHAR => {
            character(wparam.0 as u16);
            done
        }
        WM_IME_STARTCOMPOSITION => {
            place_ime(hwnd);
            default()
        }
        WM_DROPFILES => {
            let paths = dropped(HDROP(wparam.0 as _));
            with_app(|app| {
                for path in &paths {
                    app.open(path, None);
                }
            });
            done
        }
        WM_COPYDATA => {
            let data = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };

            if data.dwData != COPY_PATHS {
                return done;
            }

            let units = if data.cbData == 0 {
                &[][..]
            } else {
                unsafe { std::slice::from_raw_parts(data.lpData as *const u16, data.cbData as usize / 2) }
            };
            let paths = units
                .split(|u| *u == 0)
                .filter(|p| !p.is_empty())
                .map(|p| PathBuf::from(OsString::from_wide(p)))
                .collect();
            // Through the queue, because the sender waits for the answer, and a dialog may be open.
            let sent = PROXY.with_borrow(|p| p.as_ref().is_some_and(|p| p.send(Msg::Open(paths))));

            LRESULT(sent as isize)
        }
        WM_QUERYENDSESSION => {
            let ready = with_app(|app| app.prepare_shutdown(&settings::folder().join("recovered")));

            // Windows then tells the user that Kilat still has something open.
            LRESULT((ready == Some(true)) as isize)
        }
        WM_ENDSESSION => {
            if wparam.0 != 0 {
                crate::update::stop();
            }

            done
        }
        WM_CLOSE => {
            let quit = with_app(|app| {
                if !app.quit {
                    app.try_quit();
                }

                app.quit
            });

            if quit == Some(true) {
                remember_place(hwnd);
                let _ = unsafe { DestroyWindow(hwnd) };
            }

            done
        }
        WM_DESTROY => {
            // A second start has to open its own window from now on.
            PROXY.set(None);
            unsafe { PostQuitMessage(0) };
            done
        }
        _ => default(),
    }
}

fn timer(hwnd: HWND, id: usize) {
    match id {
        TIMER_BLINK => {
            BLINKS.set(BLINKS.get() + 1);

            // After a while without input the caret stays on, so that an idle window costs nothing.
            if BLINKS.get() > 20 && with_app(|app| app.ui.caret_on) == Some(true) {
                let _ = unsafe { KillTimer(Some(hwnd), TIMER_BLINK) };
                return;
            }

            with_app(|app| app.blink());
        }
        TIMER_TOAST => {
            let _ = unsafe { KillTimer(Some(hwnd), TIMER_TOAST) };
            with_app(|app| app.toast_timeout());
        }
        TIMER_TIP => {
            let _ = unsafe { KillTimer(Some(hwnd), TIMER_TIP) };
            with_app(|app| app.show_tip());
        }
        // Keeps scrolling while the mouse is held outside of the text.
        TIMER_DRAG => {
            with_app(|app| {
                if app.is_dragging() {
                    let (x, y) = app.ui.mouse;
                    let bounds = app.ui.canvas.bounds();

                    if y < app.title_height() || y > bounds.h - app.ui.px(26.0) || x < 0 || x > bounds.w {
                        app.mouse_move(x, y, Mods::default());
                    }
                }
            });
        }
        _ => {}
    }
}

fn count_clicks(x: i32, y: i32) -> u32 {
    let now = unsafe { GetMessageTime() } as u32;
    let (count, time, last_x, last_y) = CLICKS.get();
    let near = (x - last_x).abs() < 5 && (y - last_y).abs() < 5;
    let quick = now.wrapping_sub(time) < unsafe { GetDoubleClickTime() };
    let count = if near && quick { count % 3 + 1 } else { 1 };
    CLICKS.set((count, now, x, y));

    count
}

fn wheel(msg: u32, wparam: WPARAM) {
    let delta = (wparam.0 >> 16) as i16 as f64 / WHEEL_DELTA as f64;
    let mut lines = 3u32;
    let _ = unsafe {
        SystemParametersInfoW(
            SPI_GETWHEELSCROLLLINES,
            0,
            Some(&mut lines as *mut _ as _),
            Default::default(),
        )
    };
    let step = delta * lines.min(20) as f64;
    // Touch pads send parts of a step; those are already smooth.
    let smooth = delta.fract() == 0.0;
    with_app(|app| {
        if msg == WM_MOUSEWHEEL {
            app.wheel(0.0, -step, mods(), smooth);
        } else {
            app.wheel(step, 0.0, mods(), smooth);
        }
    });
}

fn character(unit: u16) {
    // Characters beyond 0xFFFF arrive in two halves.
    let text = if (0xD800..0xDC00).contains(&unit) {
        HIGH_SURROGATE.set(Some(unit));
        return;
    } else if let Some(high) = HIGH_SURROGATE.take().filter(|_| (0xDC00..0xE000).contains(&unit)) {
        String::from_utf16_lossy(&[high, unit])
    } else {
        String::from_utf16_lossy(&[unit])
    };
    with_app(|app| app.text_input(&text));
}

/// Shows the window of the input method next to the caret.
fn place_ime(hwnd: HWND) {
    let Some(rect) = with_app(|app| app.ui.caret_rect) else {
        return;
    };

    unsafe {
        let context = ImmGetContext(hwnd);
        let form = COMPOSITIONFORM {
            dwStyle: CFS_POINT,
            ptCurrentPos: POINT { x: rect.x, y: rect.y },
            ..Default::default()
        };
        let _ = ImmSetCompositionWindow(context, &form);
        let _ = ImmReleaseContext(hwnd, context);
    }
}

fn dropped(drop: HDROP) -> Vec<PathBuf> {
    unsafe {
        let count = DragQueryFileW(drop, u32::MAX, None);
        let paths = (0..count)
            .map(|i| {
                let mut name = vec![0u16; DragQueryFileW(drop, i, None) as usize + 1];
                let length = DragQueryFileW(drop, i, Some(&mut name)) as usize;
                PathBuf::from(String::from_utf16_lossy(&name[..length]))
            })
            .collect();
        DragFinish(drop);

        paths
    }
}

fn remember_place(hwnd: HWND) {
    let mut place = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };

    if unsafe { GetWindowPlacement(hwnd, &mut place) }.is_err() {
        return;
    }

    let r = place.rcNormalPosition;
    let maximized = place.showCmd == SW_SHOWMAXIMIZED.0 as u32;
    with_app(|app| {
        app.settings.window = Some([
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            maximized as i32,
        ]);
        app.settings.save();
    });
}
