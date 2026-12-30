
use super::{PickerButton, Point};
use windows::Win32::Foundation::RECT;

#[derive(Debug)]
pub(super) struct Frame {
    pub(super) revision: u32,
    areas: Vec<(Option<PickerButton>, RECT)>,
}

impl Frame {
    pub(super) fn parse(json: &str, revision: u32, width: i32, height: i32) -> Option<Self> {
        if json.len() > 4096 || !(1..=16384).contains(&width) || !(1..=16384).contains(&height) {
            return None;
        }
        let (in_revision, view, rows): (u32, [f64; 2], Vec<(String, [f64; 4])>) =
            serde_json::from_str(json).ok()?;
        if in_revision != revision || rows.len() > 9 ||
            view.iter().any(|v| !v.is_finite() || !(1.0..=16384.0).contains(v)) {
            return None;
        }
        let mut areas = Vec::with_capacity(rows.len());
        let mut expected = std::collections::HashSet::new();
        for (id, [l,t,r,b]) in rows {
            if !expected.insert(id.clone()) ||
                ![l,t,r,b].into_iter().all(f64::is_finite) ||
                l < 0.0 || t < 0.0 || r > view[0] || b > view[1] || l >= r || t >= b {
                return None;
            }
            let action = match id.as_str() {
                "top" | "bottom" => None,
                "full" => Some(PickerButton::Full),
                "visible" => Some(PickerButton::Visible),
                "cancel-top" | "cancel-bottom" => Some(PickerButton::Cancel),
                "copy" => Some(PickerButton::Copy),
                "save" => Some(PickerButton::Save),
                "again" => Some(PickerButton::Again),
                _ => return None,
            };
            let px = |v: f64| (v * f64::from(width) / view[0]).round() as i32;
            let py = |v: f64| (v * f64::from(height) / view[1]).round() as i32;
            let rect = RECT { left: px(l), top: py(t), right: px(r), bottom: py(b) };
            if rect.left >= rect.right || rect.top >= rect.bottom { return None; }
            if action.is_some() && areas.iter().any(|(prev, a): &(Option<PickerButton>, RECT)|
                prev.is_some() && rect.left < a.right && rect.right > a.left &&
                rect.top < a.bottom && rect.bottom > a.top
            ) { return None; }
            areas.push((action, rect));
        }
        Some(Self { revision, areas })
    }


    pub(super) fn keyboard_order(&self) -> Vec<PickerButton> {
        self.areas.iter().filter_map(|(button,_)|*button).collect()
    }


    #[cfg(test)]
    pub(super) fn center(&self, target: PickerButton) -> Option<Point> {
        self.areas.iter().find(|(b,_)| *b==Some(target))
            .map(|(_,r)| ((r.left+r.right)/2, (r.top+r.bottom)/2))
    }

    pub(super) fn hit(&self, revision: u32, point: Point) -> Option<Option<PickerButton>> {
        if revision != self.revision { return None; }
        let mut chrome = false;
        for (action, r) in &self.areas {
            if point.0 >= r.left && point.0 < r.right && point.1 >= r.top && point.1 < r.bottom {
                if action.is_some() { return Some(*action); }
                chrome = true;
            }
        }
        chrome.then_some(None)
    }
}


use std::cell::Cell;
use std::rc::Rc;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    CreateCoreWebView2CompositionControllerCompletedHandler, ExecuteScriptCompletedHandler,
    NavigationStartingEventHandler, NavigationCompletedEventHandler, NewWindowRequestedEventHandler,
    PermissionRequestedEventHandler, DownloadStartingEventHandler,
};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::DirectComposition::*;
use windows_core::{HSTRING, IUnknown, Interface};

pub(in super::super) struct Surface {
    owned: Rc<Cell<bool>>,
    controller: ICoreWebView2Controller,
    composition: ICoreWebView2CompositionController,
    core: ICoreWebView2,
    _device: IDCompositionDevice3,
    _desktop: IDCompositionDesktopDevice,
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual2,
}
impl Drop for Surface {
    fn drop(&mut self) {
        let _ = unsafe { self.controller.Close() };
    }
}
impl Surface {
    #[cfg(test)]
    pub(in super::super) fn menu_visible(&self) -> bool {
        let mut visible = windows_core::BOOL::default();
        unsafe { self.controller.IsVisible(&mut visible) }.unwrap();
        visible.as_bool()
    }

    pub(in super::super) fn set_menu_visible(&self, visible: bool) -> bool {
        unsafe { self.controller.SetIsVisible(visible) }.is_ok()
    }
    pub(in super::super) fn start(
        hwnd: HWND, bounds: RECT, source: &ICoreWebView2Controller, live: Rc<Cell<bool>>,
        ready: impl FnOnce(Option<Self>) + 'static,
    ) -> windows_core::Result<()> {
        let source: ICoreWebView2_2 = unsafe { source.CoreWebView2()? }.cast()?;
        let env: ICoreWebView2Environment10 = unsafe { source.Environment()? }.cast()?;
        let opts = unsafe { env.CreateCoreWebView2ControllerOptions()? };
        unsafe { opts.SetIsInPrivateModeEnabled(true)? };
        let callback = CreateCoreWebView2CompositionControllerCompletedHandler::create(Box::new(move |hr, composition| {
            if hr.is_err() || !live.get() {
                if let Some(c) = composition {
                    if let Ok(ctrl) = c.cast::<ICoreWebView2Controller>() { let _ = unsafe { ctrl.Close() }; }
                }
                ready(None);
                return Ok(());
            }
            let result = composition.and_then(|c| Self::build(hwnd, bounds, c, live).ok());
            ready(result);
            Ok(())
        }));
        unsafe { env.CreateCoreWebView2CompositionControllerWithOptions(hwnd, &opts, &callback) }
    }

    fn build(hwnd: HWND, bounds: RECT, composition: ICoreWebView2CompositionController, live: Rc<Cell<bool>>) -> windows_core::Result<Self> {
        let controller: ICoreWebView2Controller = composition.cast()?;
        let desktop: IDCompositionDesktopDevice = unsafe { DCompositionCreateDevice3(None::<&IUnknown>)? };
        let device: IDCompositionDevice3 = desktop.cast()?;
        let target = unsafe { desktop.CreateTargetForHwnd(hwnd, true)? };
        let visual = unsafe { device.CreateVisual()? };
        let clip = unsafe { device.CreateRectangleClip()? };
        let core = unsafe { controller.CoreWebView2()? };
        let surface = Self { owned: live, controller, composition, core, _device: device, _desktop: desktop, _target: target, _visual: visual };
        unsafe {
            clip.SetLeft2(0.0)?; clip.SetTop2(0.0)?;
            clip.SetRight2(bounds.right as f32)?; clip.SetBottom2(bounds.bottom as f32)?;
            surface._visual.SetClip(&clip)?;
            surface._target.SetRoot(&surface._visual)?;
            surface.composition.SetRootVisualTarget(&surface._visual)?;
            let controller: ICoreWebView2Controller2 = surface.controller.cast()?;
            controller.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR{ A:0,R:0,G:0,B:0 })?;
            surface.controller.SetBounds(bounds)?;
            surface.controller.SetIsVisible(true)?;
            surface._device.Commit()?;
            let settings = surface.core.Settings()?;
            settings.SetAreDevToolsEnabled(false)?;
            settings.SetAreHostObjectsAllowed(false)?;
            settings.SetIsWebMessageEnabled(false)?;
            settings.SetAreDefaultContextMenusEnabled(false)?;
            let nav_once = Rc::new(Cell::new(true));
            let starting = NavigationStartingEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let mut uri = windows_core::PWSTR::null();
                    args.Uri(&mut uri)?;
                    let value = uri.to_string().unwrap_or_default();
                    windows::Win32::System::Com::CoTaskMemFree(Some(uri.0.cast()));
                    args.SetCancel(!(nav_once.replace(false) && value.starts_with("data:text/html")))?;
                }
                Ok(())
            }));
            let mut token = 0;
            surface.core.add_NavigationStarting(&starting, &mut token)?;
            let new_window = NewWindowRequestedEventHandler::create(Box::new(|_, args| {
                if let Some(args) = args { args.SetHandled(true)?; }
                Ok(())
            }));
            surface.core.add_NewWindowRequested(&new_window, &mut token)?;
            let deny = PermissionRequestedEventHandler::create(Box::new(|_, args| {
                if let Some(args) = args { args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?; }
                Ok(())
            }));
            surface.core.add_PermissionRequested(&deny, &mut token)?;
            let core4: ICoreWebView2_4 = surface.core.cast()?;
            let downloads = DownloadStartingEventHandler::create(Box::new(|_, args| {
                if let Some(args) = args { args.SetCancel(true)?; }
                Ok(())
            }));
            core4.add_DownloadStarting(&downloads, &mut token)?;
        }
        Ok(surface)
    }

    pub(in super::super) fn load(&self, done: impl FnOnce(bool) + 'static) -> windows_core::Result<()> {
        self.load_static(include_str!("windows_original_capture_picker.html"),done)
    }
    pub(in super::super) fn load_static(&self, html:&'static str, done:impl FnOnce(bool)+'static)->windows_core::Result<()> {
        let mut done = Some(done);
        let cb = NavigationCompletedEventHandler::create(Box::new(move |_, args| {
            if let Some(done) = done.take() {
                let mut ok = windows_core::BOOL::default();
                let ready = args.is_some_and(|a| unsafe { a.IsSuccess(&mut ok).is_ok() && ok.as_bool() });
                done(ready);
            }
            Ok(())
        }));
        let mut token = 0;
        unsafe {
            self.core.add_NavigationCompleted(&cb, &mut token)?;
            self.core.NavigateToString(&HSTRING::from(html))
        }
    }

    pub(in super::super) fn render(&self, script: &str, done: impl FnOnce(Option<String>) + 'static) -> windows_core::Result<()> {
        let mut done = Some(done);
        let cb = ExecuteScriptCompletedHandler::create(Box::new(move |hr, value| {
            if let Some(done) = done.take() { done(hr.ok().map(|()| value)); }
            Ok(())
        }));
        if !self.owned.get() { return Err(windows_core::Error::from_hresult(windows::Win32::Foundation::E_ABORT)); }
        unsafe { self.core.ExecuteScript(&HSTRING::from(script), &cb) }
    }

    pub(in super::super) fn hover(&self, p: Option<Point>) {
        let event = if p.is_some() { COREWEBVIEW2_MOUSE_EVENT_KIND_MOVE } else { COREWEBVIEW2_MOUSE_EVENT_KIND_LEAVE };
        let _ = unsafe { self.composition.SendMouseInput(event, COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE, 0,
            POINT { x: p.unwrap_or((0,0)).0, y: p.unwrap_or((0,0)).1 }) };
    }
}
