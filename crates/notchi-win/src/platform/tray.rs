//! System tray (`Shell_NotifyIconW`), global hotkey (`RegisterHotKey` w/ `MOD_NOREPEAT`),
//! `StartupApproved\Run` autostart heal, and embedded WAV chime synthesis (`PlaySoundW`).

use std::mem::size_of;

use notchi_ui::DesignStyle;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_BINARY, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, LoadIconW, PostMessageW,
    SetForegroundWindow, TrackPopupMenu, IDI_APPLICATION, MF_CHECKED, MF_SEPARATOR, MF_STRING,
    MF_UNCHECKED, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_NULL,
};

/// Tray icon identifier.
const TRAY_UID: u32 = 1;
/// Global hotkey identifier (`Win+Shift+N`).
pub const HOTKEY_TOGGLE_ID: i32 = 1;

/// Tray context menu command identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    ToggleShow,
    ToggleLyrics,
    StyleGoogle,
    StyleAnthropic,
    InstallHooks,
    UninstallHooks,
    TestHook,
    ToggleAutostart,
    Quit,
}

const CMD_TOGGLE_SHOW: usize = 1001;
const CMD_TOGGLE_LYRICS: usize = 1002;
const CMD_STYLE_GOOGLE: usize = 1003;
const CMD_STYLE_ANTHROPIC: usize = 1004;
const CMD_INSTALL_HOOKS: usize = 1005;
const CMD_UNINSTALL_HOOKS: usize = 1006;
const CMD_TEST_HOOK: usize = 1007;
const CMD_TOGGLE_AUTOSTART: usize = 1008;
const CMD_QUIT: usize = 1009;

/// Manages the tray icon and global hotkey registered against the hidden helper window.
pub struct TrayAndHotkey {
    helper_hwnd: HWND,
    tray_added: bool,
    hotkey_registered: bool,
    callback_msg: u32,
}

impl TrayAndHotkey {
    /// Creates and registers the tray icon and `Win+Shift+N` (`MOD_NOREPEAT`) hotkey.
    pub fn new(helper_hwnd: HWND, callback_msg: u32) -> Self {
        let mut s = Self {
            helper_hwnd,
            tray_added: false,
            hotkey_registered: false,
            callback_msg,
        };
        s.add_tray_icon();
        s.register_hotkey();
        s
    }

    /// Re-adds tray icon after `TaskbarCreated`.
    pub fn add_tray_icon(&mut self) {
        let mut nid = NOTIFYICONDATAW {
            cbSize: u32::try_from(size_of::<NOTIFYICONDATAW>()).unwrap_or(0),
            hWnd: self.helper_hwnd,
            uID: TRAY_UID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: self.callback_msg,
            ..Default::default()
        };
        // SAFETY: Standard system icon resource handle; `None` module loads built-in icon.
        if let Ok(icon) = unsafe { LoadIconW(None, IDI_APPLICATION) } {
            nid.hIcon = icon;
        }
        let tip = "notchi-win";
        for (dst, ch) in nid.szTip.iter_mut().zip(tip.encode_utf16()) {
            *dst = ch;
        }
        // SAFETY: `nid` is initialized with `cbSize` and live helper HWND.
        self.tray_added = unsafe { Shell_NotifyIconW(NIM_ADD, &nid).as_bool() };
    }

    /// Registers `Win+Shift+N` with `MOD_NOREPEAT`.
    pub fn register_hotkey(&mut self) {
        // VK_N = 0x4E
        // SAFETY: Registers hotkey against live helper HWND.
        self.hotkey_registered = unsafe {
            RegisterHotKey(
                Some(self.helper_hwnd),
                HOTKEY_TOGGLE_ID,
                MOD_WIN | MOD_SHIFT | MOD_NOREPEAT,
                0x4E,
            )
            .is_ok()
        };
    }

    /// Displays the native Win32 tray context menu and returns the selected command.
    pub fn show_context_menu(
        &self,
        overlay_visible: bool,
        lyrics_enabled: bool,
        autostart_enabled: bool,
        current_style: DesignStyle,
    ) -> Option<TrayCommand> {
        // SAFETY: Menu creation, appending static UTF-16 labels, tracking, and destruction
        // are all paired cleanly inside this function.
        unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return None;
            };
            let show_label = if overlay_visible {
                w!("Hide Island")
            } else {
                w!("Show Island")
            };
            let _ = AppendMenuW(menu, MF_STRING, CMD_TOGGLE_SHOW, show_label);
            let lyrics_flags = MF_STRING
                | if lyrics_enabled {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
            let _ = AppendMenuW(menu, lyrics_flags, CMD_TOGGLE_LYRICS, w!("Live Lyrics"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let google_flags = MF_STRING
                | if current_style == DesignStyle::Google {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
            let anthropic_flags = MF_STRING
                | if current_style == DesignStyle::Anthropic {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
            let _ = AppendMenuW(menu, google_flags, CMD_STYLE_GOOGLE, w!("Style: Google"));
            let _ = AppendMenuW(
                menu,
                anthropic_flags,
                CMD_STYLE_ANTHROPIC,
                w!("Style: Anthropic"),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, CMD_INSTALL_HOOKS, w!("Install Hooks"));
            let _ = AppendMenuW(menu, MF_STRING, CMD_UNINSTALL_HOOKS, w!("Uninstall Hooks"));
            let _ = AppendMenuW(menu, MF_STRING, CMD_TEST_HOOK, w!("Test Hook"));
            let auto_flags = MF_STRING
                | if autostart_enabled {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
            let _ = AppendMenuW(
                menu,
                auto_flags,
                CMD_TOGGLE_AUTOSTART,
                w!("Start with Windows"),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, w!("Quit"));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.helper_hwnd);
            let picked = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD,
                pt.x,
                pt.y,
                None,
                self.helper_hwnd,
                None,
            );
            // KB135788: force task switch so clicking outside dismisses future tray menus cleanly.
            let _ = PostMessageW(Some(self.helper_hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);

            match picked.0 as usize {
                CMD_TOGGLE_SHOW => Some(TrayCommand::ToggleShow),
                CMD_TOGGLE_LYRICS => Some(TrayCommand::ToggleLyrics),
                CMD_STYLE_GOOGLE => Some(TrayCommand::StyleGoogle),
                CMD_STYLE_ANTHROPIC => Some(TrayCommand::StyleAnthropic),
                CMD_INSTALL_HOOKS => Some(TrayCommand::InstallHooks),
                CMD_UNINSTALL_HOOKS => Some(TrayCommand::UninstallHooks),
                CMD_TEST_HOOK => Some(TrayCommand::TestHook),
                CMD_TOGGLE_AUTOSTART => Some(TrayCommand::ToggleAutostart),
                CMD_QUIT => Some(TrayCommand::Quit),
                _ => None,
            }
        }
    }
}

impl Drop for TrayAndHotkey {
    fn drop(&mut self) {
        // Stop any active in-memory chime asynchronously without blocking the UI thread (S2).
        // SAFETY: Passing `None` with `SND_ASYNC` halts `PlaySoundW` without stalling shutdown.
        let _ = unsafe { PlaySoundW(None, None, SND_ASYNC) };
        if self.hotkey_registered {
            // SAFETY: Unregisters hotkey owned by `helper_hwnd`.
            let _ = unsafe { UnregisterHotKey(Some(self.helper_hwnd), HOTKEY_TOGGLE_ID) };
        }
        if self.tray_added {
            let nid = NOTIFYICONDATAW {
                cbSize: u32::try_from(size_of::<NOTIFYICONDATAW>()).unwrap_or(0),
                hWnd: self.helper_hwnd,
                uID: TRAY_UID,
                ..Default::default()
            };
            // SAFETY: Removes tray icon previously added with `NIM_ADD`.
            let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
        }
    }
}

struct RegKeyGuard(HKEY);

impl Drop for RegKeyGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0 .0.is_null() {
            // SAFETY: Registry handle was opened/created and is closed once here.
            let _ = unsafe { RegCloseKey(self.0) };
        }
    }
}

/// Enables/disables HKCU `Run` autostart and heals disabled `StartupApproved\Run` entries.
pub fn set_autostart(enabled: bool, exe_path: &std::path::Path) -> Result<(), String> {
    const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    const APPROVED_KEY: PCWSTR =
        w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run");
    const VALUE_NAME: PCWSTR = w!("NotchiWin");

    let mut run_hkey = HKEY::default();
    // SAFETY: Standard HKCU Run key creation/open.
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE | KEY_READ,
            None,
            &mut run_hkey,
            None,
        )
    };
    if status.is_err() {
        return Err(format!("RegCreateKeyExW(Run) failed: {status:?}"));
    }
    let run_guard = RegKeyGuard(run_hkey);

    if enabled {
        let quoted = format!("\"{}\"", exe_path.to_string_lossy());
        let wide: Vec<u16> = quoted.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `wide` is NUL-terminated UTF-16 byte slice.
        let bytes =
            unsafe { std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2) };
        // SAFETY: Valid open HKCU key and live byte slice.
        let st = unsafe { RegSetValueExW(run_guard.0, VALUE_NAME, None, REG_SZ, Some(bytes)) };
        if st.is_err() {
            return Err(format!("RegSetValueExW failed: {st:?}"));
        }
        heal_startup_approved(APPROVED_KEY, VALUE_NAME);
    } else {
        // SAFETY: Removing non-existent value is harmless.
        let _ = unsafe { RegDeleteValueW(run_guard.0, VALUE_NAME) };
    }
    Ok(())
}

fn heal_startup_approved(approved_key: PCWSTR, value_name: PCWSTR) {
    let mut hkey = HKEY::default();
    // SAFETY: Opens StartupApproved\Run if present to clear Task Manager disabled byte (`0x03`).
    if unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            approved_key,
            None,
            KEY_READ | KEY_SET_VALUE,
            &mut hkey,
        )
    }
    .is_err()
    {
        return;
    }
    let guard = RegKeyGuard(hkey);
    let mut data = [0u8; 12];
    let mut len = u32::try_from(data.len()).unwrap_or(12);
    // SAFETY: `data` buffer holds 12 bytes matching `len`.
    let rc = unsafe {
        RegQueryValueExW(
            guard.0,
            value_name,
            None,
            None,
            Some(data.as_mut_ptr()),
            Some(&mut len),
        )
    };
    if rc.is_ok() && len >= 1 && data[0] != 0x02 {
        data[0] = 0x02;
        // SAFETY: Rewrites the 12-byte StartupApproved flag to enabled (`0x02`).
        let _ = unsafe { RegSetValueExW(guard.0, value_name, None, REG_BINARY, Some(&data)) };
    }
}

/// Plays a pre-synthesized immutable in-memory 16-bit mono PCM WAV chime asynchronously.
///
/// Storing all 3 chimes inside an immutable `'static` `OnceLock<[Vec<u8>; 3]>` guarantees
/// `winmm.dll` never reads a mutated or freed buffer under `SND_MEMORY | SND_ASYNC` (S2).
pub fn play_chime(kind: &str) {
    use std::sync::OnceLock;
    static WAV_BANK: OnceLock<[Vec<u8>; 3]> = OnceLock::new();
    let bank = WAV_BANK.get_or_init(|| {
        [
            build_two_tone_wav(587.33_f32, 880.0_f32, 180u32), // default / done
            build_two_tone_wav(660.0_f32, 880.0_f32, 160u32),  // permission
            build_two_tone_wav(523.25_f32, 659.25_f32, 140u32), // question
        ]
    });
    let idx = match kind {
        "permission" => 1,
        "question" => 2,
        _ => 0,
    };
    let ptr = bank[idx].as_ptr().cast::<u16>();
    // SAFETY: `bank[idx]` has immutable `'static` lifetime and is never mutated or dropped.
    let _ = unsafe { PlaySoundW(PCWSTR(ptr), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT) };
}

fn build_two_tone_wav(freq_a: f32, freq_b: f32, total_ms: u32) -> Vec<u8> {
    let sample_rate: u32 = 22_050;
    let num_samples = (sample_rate * total_ms) / 1000;
    let data_bytes = num_samples * 2;
    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());

    let half = num_samples / 2;
    let two_pi = std::f32::consts::TAU;
    for i in 0..num_samples {
        let t = (i as f32) / (sample_rate as f32);
        let freq = if i < half { freq_a } else { freq_b };
        let local_t = if i < half {
            (i as f32) / (half.max(1) as f32)
        } else {
            ((i - half) as f32) / ((num_samples - half).max(1) as f32)
        };
        let env = (local_t * 20.0).min(1.0) * (1.0 - local_t).max(0.0);
        let sample = (t * freq * two_pi).sin() * env * 0.22;
        let pcm = (sample * f32::from(i16::MAX)) as i16;
        wav.extend_from_slice(&pcm.to_le_bytes());
    }
    wav
}
