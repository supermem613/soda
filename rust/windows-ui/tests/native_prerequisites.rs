#![cfg(windows)]

#[path = "support/test_resource.rs"]
mod test_resource;

use std::sync::mpsc;
use std::thread;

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
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED,
};
use windows::Win32::UI::Accessibility::{CUIAutomation8, IUIAutomation};
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, ICC_BAR_CLASSES, ICC_TREEVIEW_CLASSES, INITCOMMONCONTROLSEX,
    TOOLBARCLASSNAMEW, WC_TREEVIEWW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageW, IsWindowVisible, PostMessageW,
    TranslateMessage, MSG, WINDOW_EX_STYLE, WM_APP, WS_CHILD, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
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

struct CompletionWake(HWND);

impl Drop for CompletionWake {
    fn drop(&mut self) {
        // Wake the owner even when the automation thread fails. It must join this
        // thread before destroying the window.
        unsafe {
            PostMessageW(Some(self.0), WM_APP, Default::default(), Default::default())
                .expect("owned native UIA completion wake must be delivered");
        }
    }
}

#[test]
fn actual_controls_mta_uia_directwrite_and_direct2d_are_available() -> Result<()> {
    // All UI/COM objects below stay in their owning thread. The only cross-thread
    // handle is the test window, which remains alive until the automation thread joins.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _apartment = Apartment;
        InitCommonControlsEx(&INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_TREEVIEW_CLASSES | ICC_BAR_CLASSES,
        })
        .ok()?;
        let desktop = test_resource::ActiveDesktop::reserve()?;
        // Geometry is the measured 96-DPI reference fixture, not an application limit.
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
        let tree = CreateWindowExW(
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
        let toolbar = CreateWindowExW(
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
        let text: Vec<u16> = "one\tTWO\0three\r\ncaf\u{e9} e\u{301} \u{1f600} \u{5d0}\u{5d1}"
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
        drop(desktop);
        let raw_parent = parent.0 .0 as usize;
        let raw_tree = tree.0 as usize;
        let raw_toolbar = toolbar.0 as usize;
        let (sender, receiver) = mpsc::channel();
        let worker = thread::spawn(move || {
            let _wake = CompletionWake(HWND(raw_parent as *mut _));
            let result = (|| -> Result<()> {
                CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
                let _apartment = Apartment;
                let automation: IUIAutomation =
                    CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
                let tree = automation.ElementFromHandle(HWND(raw_tree as *mut _))?;
                assert_eq!(tree.CurrentClassName()?.to_string(), "SysTreeView32");
                let toolbar = automation.ElementFromHandle(HWND(raw_toolbar as *mut _))?;
                assert_eq!(toolbar.CurrentClassName()?.to_string(), "ToolbarWindow32");
                Ok(())
            })();
            sender
                .send(result)
                .expect("UI test receiver must stay alive");
        });
        loop {
            let mut message = MSG::default();
            let status = GetMessageW(&mut message, None, 0, 0).0;
            assert!(
                status > 0,
                "native runner message pump failed or quit early"
            );
            if message.message == WM_APP {
                break;
            }
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        worker
            .join()
            .expect("native UIA client must finish without panic");
        receiver
            .recv()
            .expect("native UIA result must be delivered")?;
        drop(target);
        drop(parent);
    }
    Ok(())
}
