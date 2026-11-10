#![cfg(windows)]

#[path = "support/test_resource.rs"]
mod test_resource;

use windows::core::{w, Result};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U;
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_PROPERTIES,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_METRICS,
};
use windows::Win32::System::Com::{
    CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, ICC_BAR_CLASSES, ICC_TREEVIEW_CLASSES, INITCOMMONCONTROLSEX,
    TOOLBARCLASSNAMEW, WC_TREEVIEWW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, IsWindowVisible, WINDOW_EX_STYLE, WS_CHILD,
    WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        // Every instance is created only after successful initialization on this thread.
        unsafe { CoUninitialize() };
    }
}

struct OwnedWindow(HWND);

impl Drop for OwnedWindow {
    fn drop(&mut self) {
        let _desktop = test_resource::ActiveDesktop::reserve()
            .expect("owned prerequisite window destruction reservation");
        // The test owns the parent. Destruction also releases its child controls.
        unsafe { DestroyWindow(self.0).expect("owned native test window must be destroyed") };
    }
}

#[test]
fn actual_controls_directwrite_and_direct2d_are_available() -> Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _apartment = Apartment;
        InitCommonControlsEx(&INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_TREEVIEW_CLASSES | ICC_BAR_CLASSES,
        })
        .ok()?;
        let desktop = test_resource::ActiveDesktop::reserve()?;
        let parent = OwnedWindow(CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("STATIC"),
            w!("Soda independent native runner self-test"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            0,
            0,
            1361,
            944,
            None,
            None,
            None,
            None,
        )?);
        assert!(IsWindowVisible(parent.0).as_bool());
        let _tree = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            WC_TREEVIEWW,
            w!("Files"),
            WS_CHILD | WS_VISIBLE,
            0,
            27,
            426,
            835,
            Some(parent.0),
            None,
            None,
            None,
        )?;
        let _toolbar = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            TOOLBARCLASSNAMEW,
            w!("Review"),
            WS_CHILD | WS_VISIBLE,
            0,
            0,
            1361,
            27,
            Some(parent.0),
            None,
            None,
            None,
        )?;
        let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let format = write.CreateTextFormat(
            w!("Consolas"),
            None,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            16.0,
            w!("en-US"),
        )?;
        let text: Vec<u16> = "one\tTWO\0three\r\ncaf\u{e9} e\u{301} 😀 אב"
            .encode_utf16()
            .collect();
        let layout = write.CreateTextLayout(&text, &format, 913.0, 835.0)?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut metrics)?;
        assert!(metrics.widthIncludingTrailingWhitespace > 0.0);
        assert!(metrics.height > 0.0);
        let draw: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let target = draw.CreateHwndRenderTarget(
            &D2D1_RENDER_TARGET_PROPERTIES::default(),
            &D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd: parent.0,
                pixelSize: D2D_SIZE_U {
                    width: 1361,
                    height: 944,
                },
                ..Default::default()
            },
        )?;
        target.BeginDraw();
        target.EndDraw(None, None)?;
        drop(target);
        drop(desktop);
    }
    Ok(())
}
