//! The Win32 calls. Every `unsafe` block is a plain call into user32,
//! gdi32, kernel32 or dwmapi with arguments built right there; the notes
//! say what each relies on.
#![allow(unsafe_code)]

use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::null_mut;
use std::time::Duration;

use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{CloseHandle, GlobalFree, HANDLE, HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS,
    HBITMAP, HDC, SRCCOPY,
};
use windows_sys::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenIntegrityLevel,
    TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::Xps::PrintWindow;
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows_sys::Win32::System::Threading::{
    AttachThreadInput, GetCurrentProcess, GetCurrentThreadId, OpenProcess, OpenProcessToken,
    QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, VK_CONTROL, VK_MENU, VK_RETURN, VK_SHIFT, VK_TAB,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo,
    GetSystemMetrics, GetWindow, GetWindowLongW, GetWindowRect, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, PostMessageW,
    SetForegroundWindow, ShowWindow, ES_PASSWORD, GUITHREADINFO, GWL_EXSTYLE, GWL_STYLE, GW_OWNER,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_MAXIMIZE,
    SW_MINIMIZE, SW_RESTORE, WM_CLOSE, WS_EX_TOOLWINDOW,
};

use crate::{Bgra, Combo, ComputerError, Result, ShowCommand, WindowInfo};

/// `CF_UNICODETEXT` (13): UTF-16 text, the format every program offers.
const CF_UNICODETEXT: u32 = 13;
/// `PW_RENDERFULLCONTENT`: windows drawn by the GPU (browsers, WebView)
/// come out too, not black.
const PW_RENDERFULLCONTENT: u32 = 2;

fn hwnd(handle: isize) -> HWND {
    handle as HWND
}

fn exists(h: HWND) -> bool {
    // SAFETY: IsWindow accepts any value and only answers whether it names
    // a window.
    unsafe { IsWindow(h) != 0 }
}

// ------------------------------------------------------------- windows

unsafe extern "system" fn push_window(h: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` is the `&mut Vec<isize>` that `top_level` passes to
    // EnumWindows, alive and not otherwise borrowed during the call.
    let list = unsafe { &mut *(lparam as *mut Vec<isize>) };
    list.push(h as isize);
    1
}

/// Every top-level window, front to back.
fn top_level() -> Vec<isize> {
    let mut list: Vec<isize> = Vec::new();
    // SAFETY: the callback only pushes into `list`, which outlives the call.
    unsafe {
        EnumWindows(Some(push_window), &mut list as *mut Vec<isize> as LPARAM);
    }
    list
}

fn title(h: HWND) -> String {
    // SAFETY: the buffer is `len + 1` units and its size is passed along.
    unsafe {
        let len = GetWindowTextLengthW(h);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 1];
        let n = GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..n.clamp(0, len) as usize])
    }
}

fn class_name(h: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: the buffer's size is passed along.
    let n = unsafe { GetClassNameW(h, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.clamp(0, 256) as usize])
}

fn pid_of(h: HWND) -> u32 {
    let mut pid = 0u32;
    // SAFETY: `pid` is a valid out pointer.
    unsafe { GetWindowThreadProcessId(h, &mut pid) };
    pid
}

fn thread_of(h: HWND) -> u32 {
    // SAFETY: a null out pointer is allowed (only the thread id is wanted).
    unsafe { GetWindowThreadProcessId(h, null_mut()) }
}

fn process_name(pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    // SAFETY: the process handle is checked and closed; the name buffer's
    // size goes in `size` and comes back as the length written.
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if p.is_null() {
            return String::new();
        }
        let mut buf = vec![0u16; 1024];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut size);
        CloseHandle(p);
        if ok == 0 {
            return String::new();
        }
        let path = String::from_utf16_lossy(&buf[..(size as usize).min(buf.len())]);
        path.rsplit(['\\', '/'])
            .next()
            .unwrap_or_default()
            .to_string()
    }
}

fn info(h: HWND) -> WindowInfo {
    let pid = pid_of(h);
    WindowInfo {
        handle: h as isize,
        pid,
        title: title(h),
        process: process_name(pid),
    }
}

fn cloaked(h: HWND) -> bool {
    let mut v: u32 = 0;
    // SAFETY: `v` is a 4-byte out value, the size DWMWA_CLOAKED writes.
    let hr = unsafe {
        DwmGetWindowAttribute(
            h,
            DWMWA_CLOAKED as u32,
            &mut v as *mut u32 as *mut c_void,
            size_of::<u32>() as u32,
        )
    };
    hr == 0 && v != 0
}

/// A window a person sees in the taskbar: visible, not owned by another,
/// not a tool palette, not hidden by the system (suspended Store apps).
fn listed(h: HWND) -> bool {
    // SAFETY: plain queries on a handle from EnumWindows.
    let (visible, owner, ex) = unsafe {
        (
            IsWindowVisible(h) != 0,
            GetWindow(h, GW_OWNER),
            GetWindowLongW(h, GWL_EXSTYLE) as u32,
        )
    };
    visible && owner.is_null() && ex & WS_EX_TOOLWINDOW == 0 && !cloaked(h)
}

/// The visible top-level windows with a title, front to back.
pub fn windows() -> Vec<WindowInfo> {
    top_level()
        .into_iter()
        .map(hwnd)
        .filter(|&h| listed(h))
        .map(info)
        .filter(|w| !w.title.trim().is_empty() && w.title != "Program Manager")
        .collect()
}

/// The window that gets keyboard input now. `None` when there is none, or
/// it is on another desktop (a UAC prompt, the lock screen).
pub fn foreground() -> Option<WindowInfo> {
    // SAFETY: no arguments.
    let h = unsafe { GetForegroundWindow() };
    (!h.is_null()).then(|| info(h))
}

/// Brings the window to the front. Windows may refuse; the caller checks
/// the foreground window afterwards.
pub fn focus(handle: isize) -> Result<()> {
    let h = hwnd(handle);
    if !exists(h) {
        return Err(ComputerError::WindowGone);
    }
    // SAFETY: plain calls on a live window; the input attachment is undone
    // before returning.
    unsafe {
        if IsIconic(h) != 0 {
            ShowWindow(h, SW_RESTORE);
        }
        let front = GetForegroundWindow();
        let front_thread = if front.is_null() { 0 } else { thread_of(front) };
        let me = GetCurrentThreadId();
        // The system lets the thread that owns the foreground hand it over.
        let attached =
            front_thread != 0 && front_thread != me && AttachThreadInput(me, front_thread, 1) != 0;
        BringWindowToTop(h);
        SetForegroundWindow(h);
        if attached {
            AttachThreadInput(me, front_thread, 0);
        }
    }
    Ok(())
}

pub fn show(handle: isize, cmd: ShowCommand) -> Result<()> {
    let h = hwnd(handle);
    if !exists(h) {
        return Err(ComputerError::WindowGone);
    }
    let sw = match cmd {
        ShowCommand::Minimize => SW_MINIMIZE,
        ShowCommand::Maximize => SW_MAXIMIZE,
        ShowCommand::Restore => SW_RESTORE,
    };
    // SAFETY: plain call on a live window (the result is the previous
    // visibility, not an error).
    unsafe { ShowWindow(h, sw) };
    Ok(())
}

/// Asks the window to close, as its X button does (the program may ask to
/// save first).
pub fn close(handle: isize) -> Result<()> {
    let h = hwnd(handle);
    if !exists(h) {
        return Err(ComputerError::WindowGone);
    }
    // SAFETY: WM_CLOSE takes no parameters.
    if unsafe { PostMessageW(h, WM_CLOSE, 0, 0) } == 0 {
        return Err(ComputerError::Api("WM_CLOSE"));
    }
    Ok(())
}

/// Whether the control with the keyboard focus in that window's thread is
/// a classic password box. Fields drawn by browsers and modern apps are
/// not visible this way.
pub fn focused_is_password(handle: isize) -> bool {
    let h = hwnd(handle);
    let mut gui = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `gui` is sized as the API requires.
    let ok = unsafe { GetGUIThreadInfo(thread_of(h), &mut gui) } != 0;
    if !ok || gui.hwndFocus.is_null() {
        return false;
    }
    // SAFETY: plain query on the focused control.
    let style = unsafe { GetWindowLongW(gui.hwndFocus, GWL_STYLE) };
    class_name(gui.hwndFocus).to_lowercase().contains("edit") && style & ES_PASSWORD != 0
}

/// The mandatory integrity level (the RID: 0x2000 medium, 0x3000 high) of
/// the process behind `process`, or `None` when its token cannot be read.
///
/// # Safety
/// `process` is a live process handle (or the current-process pseudo
/// handle) with query access.
unsafe fn integrity_of(process: HANDLE) -> Option<u32> {
    let mut token: HANDLE = null_mut();
    // SAFETY: `token` is a valid out value and is closed on every path; the
    // label buffer is 8-byte aligned and sized as the system asked, and the
    // SID it points to lives inside it until it is dropped.
    unsafe {
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let mut needed = 0u32;
        GetTokenInformation(token, TokenIntegrityLevel, null_mut(), 0, &mut needed);
        if needed == 0 || needed > 4096 {
            CloseHandle(token);
            return None;
        }
        let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
        let ok = GetTokenInformation(
            token,
            TokenIntegrityLevel,
            buf.as_mut_ptr() as *mut c_void,
            needed,
            &mut needed,
        );
        CloseHandle(token);
        if ok == 0 {
            return None;
        }
        let label = &*(buf.as_ptr() as *const TOKEN_MANDATORY_LABEL);
        let sid = label.Label.Sid;
        if sid.is_null() {
            return None;
        }
        let count = *GetSidSubAuthorityCount(sid);
        if count == 0 {
            return None;
        }
        Some(*GetSidSubAuthority(sid, u32::from(count) - 1))
    }
}

/// Whether the process runs at a higher integrity level than BURO (opened
/// "como administrador", or a protected system process). Windows drops the
/// keys BURO sends to its windows without saying so (UIPI), so the tools
/// refuse instead of reporting keys that never arrived. When the process
/// cannot be read, it counts as higher.
pub fn runs_above_buro(pid: u32) -> bool {
    // SAFETY: the current-process pseudo handle needs no closing.
    let Some(me) = (unsafe { integrity_of(GetCurrentProcess()) }) else {
        return false;
    };
    // SAFETY: the handle is checked and closed.
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if p.is_null() {
            return true;
        }
        let them = integrity_of(p);
        CloseHandle(p);
        them.is_none_or(|t| t > me)
    }
}

// ------------------------------------------------------------- keyboard

fn key(vk: u16, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn press(inputs: &mut Vec<INPUT>, vk: u16, extended: bool) {
    let ext = if extended { KEYEVENTF_EXTENDEDKEY } else { 0 };
    inputs.push(key(vk, 0, ext));
    inputs.push(key(vk, 0, ext | KEYEVENTF_KEYUP));
}

fn send(inputs: &[INPUT]) -> Result<()> {
    if inputs.is_empty() {
        return Ok(());
    }
    // SAFETY: the slice and its element size are passed together.
    let sent = unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            size_of::<INPUT>() as i32,
        )
    };
    if sent as usize != inputs.len() {
        return Err(ComputerError::Api("SendInput"));
    }
    Ok(())
}

/// Types the text into whatever has the keyboard focus (the caller has
/// just checked which window that is). Line breaks press Enter, tabs Tab.
pub fn send_text(text: &str) -> Result<()> {
    let mut inputs = Vec::with_capacity(text.len() * 2);
    for c in text.chars() {
        match c {
            '\r' => {}
            '\n' => press(&mut inputs, VK_RETURN, false),
            '\t' => press(&mut inputs, VK_TAB, false),
            c => {
                let mut units = [0u16; 2];
                for &u in c.encode_utf16(&mut units).iter() {
                    inputs.push(key(0, u, KEYEVENTF_UNICODE));
                    inputs.push(key(0, u, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
                }
            }
        }
    }
    send(&inputs)
}

/// One shortcut: modifiers down, the key, modifiers up.
pub fn send_combo(combo: Combo) -> Result<()> {
    let mods: Vec<u16> = [
        (combo.ctrl, VK_CONTROL),
        (combo.alt, VK_MENU),
        (combo.shift, VK_SHIFT),
    ]
    .into_iter()
    .filter_map(|(on, vk)| on.then_some(vk))
    .collect();
    let mut inputs = Vec::new();
    for &m in &mods {
        inputs.push(key(m, 0, 0));
    }
    press(&mut inputs, combo.vk, combo.extended);
    for &m in mods.iter().rev() {
        inputs.push(key(m, 0, KEYEVENTF_KEYUP));
    }
    send(&inputs)
}

// ------------------------------------------------------------ clipboard

/// The clipboard, open; closed when dropped.
struct Clipboard;

impl Clipboard {
    fn open() -> Result<Self> {
        // Another program may hold it for a moment.
        for _ in 0..10 {
            // SAFETY: a null owner is allowed (the current task owns it).
            if unsafe { OpenClipboard(null_mut()) } != 0 {
                return Ok(Self);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Err(ComputerError::ClipboardBusy)
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: this value exists only while the clipboard is open.
        unsafe { CloseClipboard() };
    }
}

/// The clipboard's text, at most `max_units` UTF-16 units of it.
pub fn clipboard_text(max_units: usize) -> Result<String> {
    let _open = Clipboard::open()?;
    // SAFETY: the clipboard is open; the data handle stays valid until it
    // closes; the locked memory is read within `GlobalSize` and unlocked.
    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT) == 0 {
            return Err(ComputerError::NoText);
        }
        let h = GetClipboardData(CF_UNICODETEXT);
        if h.is_null() {
            return Err(ComputerError::NoText);
        }
        let p = GlobalLock(h) as *const u16;
        if p.is_null() {
            return Err(ComputerError::Api("GlobalLock"));
        }
        let units = GlobalSize(h) / 2;
        let all = std::slice::from_raw_parts(p, units);
        let len = all.iter().position(|&u| u == 0).unwrap_or(units);
        let text = String::from_utf16_lossy(&all[..len.min(max_units)]);
        GlobalUnlock(h);
        Ok(text)
    }
}

/// Replaces the clipboard's content with the text. The new text is ready
/// in memory before the clipboard is opened and emptied, so a failure to
/// allocate never leaves the person's clipboard wiped.
pub fn set_clipboard_text(text: &str) -> Result<()> {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: the block is allocated for `wide` and written within it; it is
    // freed on every path below except a successful SetClipboardData, after
    // which the system owns it.
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2);
        if h.is_null() {
            return Err(ComputerError::Api("GlobalAlloc"));
        }
        let p = GlobalLock(h) as *mut u16;
        if p.is_null() {
            GlobalFree(h);
            return Err(ComputerError::Api("GlobalLock"));
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
        GlobalUnlock(h);
        let _open = match Clipboard::open() {
            Ok(c) => c,
            Err(e) => {
                GlobalFree(h);
                return Err(e);
            }
        };
        if EmptyClipboard() == 0 {
            GlobalFree(h);
            return Err(ComputerError::Api("EmptyClipboard"));
        }
        if SetClipboardData(CF_UNICODETEXT, h).is_null() {
            GlobalFree(h);
            return Err(ComputerError::Api("SetClipboardData"));
        }
    }
    Ok(())
}

// --------------------------------------------------------------- screen

/// The pixels of a bitmap, top row first. The bitmap must not be selected
/// in a device context.
fn read_bits(dc: HDC, bmp: HBITMAP, w: i32, h: i32) -> Result<Bgra> {
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            // Negative: top-down rows.
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pixels = vec![0u8; w as usize * h as usize * 4];
    // SAFETY: the buffer holds `h` rows of `w` 32-bit pixels, as `bmi` asks.
    let lines = unsafe {
        GetDIBits(
            dc,
            bmp,
            0,
            h as u32,
            pixels.as_mut_ptr() as *mut c_void,
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    if lines != h {
        return Err(ComputerError::Api("GetDIBits"));
    }
    Ok(Bgra {
        width: w as u32,
        height: h as u32,
        pixels,
    })
}

/// Draws into a fresh bitmap of `w × h` with `draw(memory_dc, screen_dc)`
/// and reads it back. Every GDI object is released.
fn capture_with(w: i32, h: i32, draw: impl FnOnce(HDC, HDC) -> bool) -> Result<Bgra> {
    if w <= 0 || h <= 0 {
        return Err(ComputerError::Empty);
    }
    // SAFETY: each object created here is checked and released below, in
    // reverse order; the bitmap is deselected before it is read.
    unsafe {
        let screen = GetDC(null_mut());
        if screen.is_null() {
            return Err(ComputerError::Api("GetDC"));
        }
        let mem = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let result = if mem.is_null() || bmp.is_null() {
            Err(ComputerError::Api("CreateCompatibleBitmap"))
        } else {
            let old = SelectObject(mem, bmp);
            let drawn = draw(mem, screen);
            SelectObject(mem, old);
            if drawn {
                read_bits(mem, bmp, w, h)
            } else {
                Err(ComputerError::Api("BitBlt"))
            }
        };
        if !bmp.is_null() {
            DeleteObject(bmp);
        }
        if !mem.is_null() {
            DeleteDC(mem);
        }
        ReleaseDC(null_mut(), screen);
        result
    }
}

fn blit(mem: HDC, screen: HDC, x: i32, y: i32, w: i32, h: i32) -> bool {
    // SAFETY: both device contexts are live for the call.
    unsafe { BitBlt(mem, 0, 0, w, h, screen, x, y, SRCCOPY | CAPTUREBLT) != 0 }
}

/// Every monitor, as one picture.
pub fn capture_screen() -> Result<Bgra> {
    // SAFETY: plain queries.
    let (x, y, w, h) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    capture_with(w, h, |mem, screen| blit(mem, screen, x, y, w, h))
}

/// One window, also the parts another window covers. Falls back to what
/// the screen shows where the window is.
pub fn capture_window(handle: isize) -> Result<Bgra> {
    let h = hwnd(handle);
    if !exists(h) {
        return Err(ComputerError::WindowGone);
    }
    // SAFETY: plain query.
    if unsafe { IsIconic(h) } != 0 {
        return Err(ComputerError::Minimized);
    }
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: `rect` is a valid out value of the size given.
    let framed = unsafe {
        DwmGetWindowAttribute(
            h,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            &mut rect as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        )
    } == 0;
    let mut outer = rect;
    // SAFETY: `outer` is a valid out value.
    if unsafe { GetWindowRect(h, &mut outer) } == 0 {
        return Err(ComputerError::WindowGone);
    }
    if !framed {
        rect = outer;
    }
    let (w, ht) = (rect.right - rect.left, rect.bottom - rect.top);
    let (ow, oh) = (outer.right - outer.left, outer.bottom - outer.top);
    // PrintWindow draws the whole outer rectangle (with the invisible
    // resize border); the visible frame is cut out of it.
    let printed = capture_with(ow, oh, |mem, _| {
        // SAFETY: a live window and a live memory DC.
        unsafe { PrintWindow(h, mem, PW_RENDERFULLCONTENT) != 0 }
    })
    .map(|full| crop(&full, rect.left - outer.left, rect.top - outer.top, w, ht));
    match printed {
        Ok(Some(img)) => Ok(img),
        _ => capture_with(w, ht, |mem, screen| {
            blit(mem, screen, rect.left, rect.top, w, ht)
        }),
    }
}

fn crop(img: &Bgra, x: i32, y: i32, w: i32, h: i32) -> Option<Bgra> {
    if x < 0 || y < 0 || w <= 0 || h <= 0 {
        return None;
    }
    let (x, y, w, h) = (x as u32, y as u32, w as u32, h as u32);
    if x + w > img.width || y + h > img.height {
        return None;
    }
    let mut pixels = Vec::with_capacity(w as usize * h as usize * 4);
    for row in y..y + h {
        let start = ((row * img.width + x) * 4) as usize;
        pixels.extend_from_slice(&img.pixels[start..start + w as usize * 4]);
    }
    Some(Bgra {
        width: w,
        height: h,
        pixels,
    })
}
