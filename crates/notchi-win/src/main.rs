#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

//! `notchi-win` desktop island executable (supports `--headless` on Linux and Windows).

#[cfg(windows)]
fn harden_dll_search_order() {
    use windows::Win32::System::LibraryLoader::{
        SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32,
    };
    // SAFETY: Called once at process startup before any dynamic library load.
    let _ = unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}

#[cfg(windows)]
fn probe_windows_links() -> usize {
    use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager;
    use windows::Win32::Foundation::{LocalFree, HLOCAL, HMODULE};
    use windows::Win32::Graphics::Direct2D::{
        D2D1CreateFactory, ID2D1Factory1, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    };
    use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
    };
    use windows::Win32::Graphics::DirectComposition::{
        DCompositionCreateDevice, IDCompositionDevice,
    };
    use windows::Win32::Graphics::DirectWrite::{
        DWriteCreateFactory, IDWriteFactory, DWRITE_FACTORY_TYPE_SHARED,
    };
    use windows::Win32::Graphics::Dwm::DwmIsCompositionEnabled;
    use windows::Win32::Graphics::Dxgi::{IDXGIAdapter, IDXGIDevice};
    use windows::Win32::Graphics::Gdi::{GetStockObject, NULL_BRUSH};
    use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS};
    use windows::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
    use windows::Win32::Security::Cryptography::{CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN};
    use windows::Win32::Storage::FileSystem::GetFileAttributesW;
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::LibraryLoader::{LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
    use windows::Win32::System::Registry::{RegCloseKey, HKEY};
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::Controls::WM_MOUSELEAVE;
    use windows::Win32::UI::HiDpi::GetDpiForSystem;
    use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, HOT_KEY_MODIFIERS};
    use windows::Win32::UI::Shell::SHQueryUserNotificationState;
    use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

    let mut score = usize::try_from(WM_MOUSELEAVE).unwrap_or(0);
    let exec_all = std::env::args().any(|a| a == "__m0_exec_all_apis");
    if exec_all {
        // Never invoked during normal runs; forces PE32+ IAT entries for M0 objdump -p audit.
        // SAFETY: Unreachable unless explicitly passed `__m0_exec_all_apis` during link testing.
        unsafe {
            let _ = GlobalSystemMediaTransportControlsSessionManager::RequestAsync();
            let _: windows_core::Result<ID2D1Factory1> =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None);
            let levels = [D3D_FEATURE_LEVEL_11_0];
            let _ = D3D11CreateDevice(
                None::<&IDXGIAdapter>,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                None,
                None,
                None,
            );
            let _ = DCompositionCreateDevice::<Option<&IDXGIDevice>, IDCompositionDevice>(None);
            let _: windows_core::Result<IDWriteFactory> =
                DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED);
            let _ = DwmIsCompositionEnabled();
            let _ = GetStockObject(NULL_BRUSH);
            let _ = PlaySoundW(None, None, SND_ALIAS);
            let _ = ConvertStringSecurityDescriptorToSecurityDescriptorW(
                windows_core::PCWSTR::null(),
                1,
                std::ptr::null_mut(),
                None,
            );
            let _ = CryptProtectData(
                std::ptr::null(),
                windows_core::PCWSTR::null(),
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                std::ptr::null_mut(),
            );
            let _ = GetFileAttributesW(windows_core::PCWSTR::null());
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let _ = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            let _ = LoadLibraryExW(
                windows_core::PCWSTR::null(),
                None,
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            );
            let _ = RegCloseKey(HKEY::default());
            let _ = LocalFree(Some(HLOCAL::default()));
            let _ = RegisterHotKey(None, 0, HOT_KEY_MODIFIERS(0), 0);
            let _ = SHQueryUserNotificationState();
            let _ = AllowSetForegroundWindow(0);
        }
    }
    // SAFETY: GetCurrentProcessId and GetDpiForSystem have no memory preconditions.
    unsafe {
        score = score.wrapping_add(GetCurrentProcessId() as usize);
        score = score.wrapping_add(GetDpiForSystem() as usize);
    }
    score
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

fn main() {
    #[cfg(windows)]
    harden_dll_search_order();

    let args: Vec<String> = std::env::args().collect();
    let headless = args.iter().any(|a| a == "--headless");
    let probe = args.iter().any(|a| a == "--probe-links");

    let _ver = notchi_ui::protocol_version();

    if probe {
        let roots = notchi_lyrics::probe_net_client().unwrap_or(0);
        let hash = notchi_lyrics::sha256_prefix4("notchi-win");
        let codecs = probe_image_codecs();
        #[cfg(windows)]
        let win_score = probe_windows_links();
        #[cfg(not(windows))]
        let win_score = 0usize;
        println!("probe ok roots={roots} hash={hash} codecs={codecs} win={win_score}");
        return;
    }

    if headless {
        let _ = tracing_subscriber::fmt().with_target(false).try_init();
        let mut buf = [0u8; 32];
        let _ = getrandom::getrandom(&mut buf);
        zeroize::Zeroize::zeroize(&mut buf);
        println!(
            "notchi-win headless ok (protocol v{})",
            notchi_protocol::PROTOCOL_VERSION
        );
    }
}
