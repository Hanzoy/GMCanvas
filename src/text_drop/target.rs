use std::{cell::Cell, ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
use windows::{
    core::{implement, Result},
    Win32::{
        Foundation::{E_POINTER, HGLOBAL, HWND, POINT, POINTL, S_OK},
        System::{
            Com::{
                CoCreateInstance, IDataObject, CLSCTX_INPROC_SERVER, DVASPECT_CONTENT, FORMATETC,
                TYMED_HGLOBAL,
            },
            Memory::{GlobalLock, GlobalSize, GlobalUnlock},
            Ole::{
                IDropTarget, IDropTarget_Impl, ReleaseStgMedium, CF_HDROP, CF_UNICODETEXT,
                CLIPBOARD_FORMAT, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_MOVE, DROPEFFECT_NONE,
            },
            SystemServices::{MK_CONTROL, MODIFIERKEYS_FLAGS},
        },
        UI::Shell::{CLSID_DragDropHelper, DragQueryFileW, IDropTargetHelper, HDROP},
    },
};

pub(super) enum Event {
    Hover(POINTL, bool), // true for files
    Leave,
    Text(POINTL, String, bool), // true for a local move
    Files(POINTL, Vec<PathBuf>),
}

pub(super) fn target(
    hwnd: HWND,
    notify: impl Fn(Event) -> bool + 'static,
    can_move: impl Fn() -> bool + 'static,
) -> IDropTarget {
    Target {
        hwnd,
        helper: unsafe { CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER) }.ok(),
        notify: Box::new(notify),
        can_move: Box::new(can_move),
        format: Cell::new(None),
    }
    .into()
}

#[implement(IDropTarget)]
struct Target {
    hwnd: HWND,
    helper: Option<IDropTargetHelper>,
    notify: Box<dyn Fn(Event) -> bool>,
    can_move: Box<dyn Fn() -> bool>,
    format: Cell<Option<CLIPBOARD_FORMAT>>,
}

fn point(pt: &POINTL) -> POINT {
    POINT { x: pt.x, y: pt.y }
}

impl Target {
    fn effect(&self, pt: &POINTL, keys: MODIFIERKEYS_FLAGS, allowed: DROPEFFECT) -> DROPEFFECT {
        let Some(kind) = self.format.get() else {
            return DROPEFFECT_NONE;
        };
        // Only our own editable selections can be moved. Recheck Ctrl on every
        // event, including Drop, so the user can change their mind mid-drag.
        let effect = if kind == CF_UNICODETEXT
            && allowed.contains(DROPEFFECT_MOVE)
            && !keys.contains(MK_CONTROL)
            && (self.can_move)()
        {
            DROPEFFECT_MOVE
        } else if allowed.contains(DROPEFFECT_COPY) {
            DROPEFFECT_COPY
        } else {
            return DROPEFFECT_NONE;
        };
        if (self.notify)(Event::Hover(*pt, kind == CF_HDROP)) {
            effect
        } else {
            DROPEFFECT_NONE
        }
    }
}

fn format(kind: CLIPBOARD_FORMAT) -> FORMATETC {
    FORMATETC {
        cfFormat: kind.0,
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    }
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        data: Option<&IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        // A file manager can also offer its paths as text. Keep file import first.
        self.format.set(data.and_then(|data| {
            [CF_HDROP, CF_UNICODETEXT]
                .into_iter()
                .find(|&kind| unsafe { data.QueryGetData(&format(kind)) == S_OK })
        }));
        let effect = unsafe { effect.as_mut() }.ok_or(E_POINTER)?;
        *effect = self.effect(pt, keys, *effect);
        if let (Some(helper), Some(data)) = (&self.helper, data) {
            let _ = unsafe { helper.DragEnter(self.hwnd, data, &point(pt), *effect) };
        }
        Ok(())
    }

    fn DragOver(
        &self,
        keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        let effect = unsafe { effect.as_mut() }.ok_or(E_POINTER)?;
        *effect = self.effect(pt, keys, *effect);
        if let Some(helper) = &self.helper {
            let _ = unsafe { helper.DragOver(&point(pt), *effect) };
        }
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        if let Some(helper) = &self.helper {
            let _ = unsafe { helper.DragLeave() };
        }
        self.format.set(None);
        (self.notify)(Event::Leave);
        Ok(())
    }

    fn Drop(
        &self,
        data: Option<&IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        // Only request the payload on release over a destination that accepts it.
        let effect = unsafe { effect.as_mut() }.ok_or(E_POINTER)?;
        *effect = self.effect(pt, keys, *effect);
        let kind = self.format.take();
        if *effect == DROPEFFECT_NONE
            || !data
                .zip(kind)
                .and_then(|(data, kind)| read(data, kind, *pt, *effect == DROPEFFECT_MOVE))
                .is_some_and(|event| (self.notify)(event))
        {
            *effect = DROPEFFECT_NONE;
            (self.notify)(Event::Leave);
        }
        if let (Some(helper), Some(data)) = (&self.helper, data) {
            let _ = unsafe { helper.Drop(data, &point(pt), *effect) };
        }
        Ok(())
    }
}

fn read(data: &IDataObject, kind: CLIPBOARD_FORMAT, pt: POINTL, moving: bool) -> Option<Event> {
    let mut medium = unsafe { data.GetData(&format(kind)) }.ok()?;
    let event = if medium.tymed != TYMED_HGLOBAL.0 as u32 {
        None
    } else if kind == CF_HDROP {
        let drop = HDROP(unsafe { medium.u.hGlobal }.0);
        let count = unsafe { DragQueryFileW(drop, u32::MAX, None) };
        let mut paths = Vec::new();
        for i in 0..count {
            let len = unsafe { DragQueryFileW(drop, i, None) } as usize;
            let mut path = vec![0; len + 1];
            let n = unsafe { DragQueryFileW(drop, i, Some(&mut path)) } as usize;
            if n != 0 {
                paths.push(PathBuf::from(OsString::from_wide(&path[..n])));
            }
        }
        (!paths.is_empty()).then_some(Event::Files(pt, paths))
    } else {
        unicode(unsafe { medium.u.hGlobal }).map(|text| Event::Text(pt, text, moving))
    };
    // OLE owns both media, including HDROP. DragFinish would free the latter twice.
    unsafe { ReleaseStgMedium(&mut medium) };
    event
}

fn unicode(handle: HGLOBAL) -> Option<String> {
    let len = unsafe { GlobalSize(handle) } / 2;
    let ptr = unsafe { GlobalLock(handle) }.cast::<u16>();
    if ptr.is_null() {
        return None;
    }
    let units = unsafe { std::slice::from_raw_parts(ptr, len) };
    let end = units.iter().position(|&c| c == 0).unwrap_or(len);
    let text = String::from_utf16_lossy(&units[..end]);
    unsafe {
        let _ = GlobalUnlock(handle);
    }
    (!text.is_empty()).then(|| text.replace("\r\n", "\n"))
}
