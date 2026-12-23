//! Port of Go `startup_windows.go`, `startup_darwin.go`, `startup_other.go`.

#[cfg(any(target_os = "windows", test))]
pub(crate) const STARTUP_MB_FLAGS_NUMERIC: u32 = 0x0005_0010;

#[cfg(any(target_os = "windows", test))]
pub(crate) fn utf16_nul(s: &str) -> Option<Vec<u16>> {
    if s.contains('\0') {
        return None;
    }
    let mut out: Vec<u16> = s.encode_utf16().collect();
    out.push(0);
    Some(out)
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn startup_dialog_texts(message: &str) -> Option<(Vec<u16>, Vec<u16>)> {
    Some((utf16_nul(message)?, utf16_nul("Proxy429")?))
}

pub fn report_startup_failure(message: &str) {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW;
        if let Some((text, caption)) = startup_dialog_texts(message) {
            unsafe {
                MessageBoxW(
                    std::ptr::null_mut(),
                    text.as_ptr(),
                    caption.as_ptr(),
                    STARTUP_MB_FLAGS_NUMERIC,
                );
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        // Go startup_darwin.go: a double-clicked .app has no terminal, so show the system alert via
        // osascript with the message passed as an argv item (no AppleScript quoting involved).
        const SCRIPT: &str =
            "on run argv\ndisplay alert \"Proxy429\" message (item 1 of argv) as critical\nend run";
        let _ = std::process::Command::new("osascript")
            .arg("-e")
            .arg(SCRIPT)
            .arg("--")
            .arg(message)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = message;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_dialog_texts_and_flags_match_go() {
        assert_eq!(STARTUP_MB_FLAGS_NUMERIC, 0x0005_0010);
        #[cfg(target_os = "windows")]
        {
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MB_TOPMOST,
            };
            assert_eq!(
                STARTUP_MB_FLAGS_NUMERIC,
                MB_OK | MB_ICONERROR | MB_TOPMOST | MB_SETFOREGROUND
            );
        }
        let (text, caption) = startup_dialog_texts("端口被占用").expect("valid text");
        let mut expected_caption: Vec<u16> = "Proxy429".encode_utf16().collect();
        expected_caption.push(0);
        assert_eq!(caption, expected_caption);
        let mut expected_text: Vec<u16> = "端口被占用".encode_utf16().collect();
        expected_text.push(0);
        assert_eq!(text, expected_text);
    }

    #[test]
    fn startup_dialog_rejects_interior_nul_like_utf16ptrfromstring() {
        assert!(utf16_nul("ok").is_some());
        assert!(utf16_nul("bad\0msg").is_none());
        assert!(startup_dialog_texts("fatal\0error").is_none());
    }
}
