use std::cell::Cell;
use windows::{
    core::{implement, ComObject, Error, Owned, Result, HRESULT},
    Win32::{
        Foundation::{
            BOOL, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, S_OK,
        },
        System::{
            Com::{
                IDataObject, DVASPECT_CONTENT, FORMATETC, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
            },
            Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GHND},
            Ole::{
                DoDragDrop, IDropSource, IDropSource_Impl, CF_UNICODETEXT, DROPEFFECT,
                DROPEFFECT_COPY, DROPEFFECT_MOVE,
            },
            SystemServices::{MK_CONTROL, MK_LBUTTON, MK_RBUTTON, MODIFIERKEYS_FLAGS},
        },
        UI::Shell::SHCreateDataObject,
    },
};

#[implement(IDropSource)]
struct Source {
    move_on_release: Cell<bool>,
}

impl IDropSource_Impl for Source_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() || keys.contains(MK_RBUTTON) {
            DRAGDROP_S_CANCEL
        } else if !keys.contains(MK_LBUTTON) {
            self.move_on_release.set(!keys.contains(MK_CONTROL));
            DRAGDROP_S_DROP
        } else {
            S_OK
        }
    }

    fn GiveFeedback(&self, _: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

fn data_object(text: &str) -> Result<IDataObject> {
    // CF_UNICODETEXT uses CRLF and a terminating UTF-16 NUL.
    let mut wide = Vec::with_capacity(text.len() + 1);
    for unit in text.encode_utf16() {
        if unit == 10 && wide.last() != Some(&13) {
            wide.push(13);
        }
        wide.push(if unit == 0 { 0xfffd } else { unit });
    }
    wide.push(0);
    let format = FORMATETC {
        cfFormat: CF_UNICODETEXT.0,
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    };
    unsafe {
        let data: IDataObject = SHCreateDataObject(None, None, None)?;
        let memory = Owned::new(GlobalAlloc(GHND, std::mem::size_of_val(wide.as_slice()))?);
        let ptr = GlobalLock(*memory).cast::<u16>();
        if ptr.is_null() {
            return Err(Error::from_win32());
        }
        ptr.copy_from_nonoverlapping(wide.as_ptr(), wide.len());
        let _ = GlobalUnlock(*memory);
        let medium = STGMEDIUM {
            tymed: format.tymed,
            u: STGMEDIUM_0 { hGlobal: *memory },
            ..Default::default()
        };
        data.SetData(&format, &medium, true)?;
        // The shell data object now owns this allocation until the last COM reference drops.
        std::mem::forget(memory);
        Ok(data)
    }
}

pub(super) fn drag(text: &str, scale: f32, color: [u8; 4], allow_move: bool) -> Result<bool> {
    let data = data_object(text)?;
    // Text remains draggable on systems where the Shell disables drag images.
    let _ = super::image::attach(&data, text, scale, color);
    let source = ComObject::new(Source {
        move_on_release: Cell::new(false),
    });
    let interface = source.to_interface::<IDropSource>();
    let allowed = if allow_move {
        DROPEFFECT_COPY | DROPEFFECT_MOVE
    } else {
        DROPEFFECT_COPY
    };
    let mut effect = DROPEFFECT::default();
    let status = unsafe { DoDragDrop(&data, &interface, allowed, &mut effect) };
    status.ok()?;
    // Cancellation also has a successful HRESULT, with an undefined final effect.
    Ok(allow_move
        && source.get().move_on_release.get()
        && status == DRAGDROP_S_DROP
        && effect == DROPEFFECT_MOVE)
}
