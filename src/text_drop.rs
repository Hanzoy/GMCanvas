//! Windows OLE owns the drag from the first movement past the click threshold.
//! egui only handles selection, the insertion caret and the actual edit.
mod image;
mod source;
mod target;

use crate::{composer::text_drag, diagnostics};
use eframe::egui::{self, Context, Id, LayerId, Pos2, RawInput, Rect, Ui};
use std::{cell::RefCell, path::PathBuf};
use target::Event;
use windows::Win32::{
    Foundation::{HWND, POINTL},
    System::Ole::{OleInitialize, OleUninitialize, RegisterDragDrop, RevokeDragDrop},
};
use windows_sys::Win32::{
    Foundation::POINT,
    Graphics::Gdi::ScreenToClient,
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, GetCapture, ReleaseCapture, VK_LBUTTON},
        WindowsAndMessaging::{GetCursorPos, WindowFromPoint, MSG},
    },
};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

thread_local! {
    static WINDOW: RefCell<Option<(HWND, Context)>> = const { RefCell::new(None) };
}

pub(crate) struct Window(HWND);

impl Window {
    pub fn register(cc: &eframe::CreationContext<'_>) -> Option<Self> {
        let RawWindowHandle::Win32(handle) = cc.window_handle().ok()?.as_raw() else {
            return None;
        };
        let hwnd = HWND(handle.hwnd.get() as _);
        let ctx = cc.egui_ctx.clone();
        // This is the UI thread, which also runs the window's message pump.
        unsafe {
            if let Err(err) = OleInitialize(None) {
                diagnostics::event(format_args!("OLE initialization failed: {err}"));
                return None;
            }
            let source_ctx = ctx.clone();
            let target = target::target(
                hwnd,
                move |event| receive(&ctx, hwnd, event),
                move || {
                    source_ctx.data(|d| {
                        d.get_temp::<LocalSource>(Id::NULL)
                            .is_some_and(|s| s.0.editable())
                    })
                },
            );
            if let Err(err) = RegisterDragDrop(hwnd, &target) {
                diagnostics::event(format_args!("OLE registration failed: {err}"));
                OleUninitialize();
                return None;
            }
        }
        WINDOW.replace(Some((hwnd, cc.egui_ctx.clone())));
        Some(Self(hwnd))
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        WINDOW.replace(None);
        unsafe {
            let _ = RevokeDragDrop(self.0);
            OleUninitialize();
        }
    }
}

fn client(ctx: &Context, hwnd: HWND, mut point: POINT) -> Option<Pos2> {
    (unsafe { ScreenToClient(hwnd.0, &mut point) } != 0)
        .then(|| egui::pos2(point.x as f32, point.y as f32) / ctx.pixels_per_point())
}

#[derive(Clone)]
struct Release {
    start: Pos2,
    end: Pos2,
    outside: bool,
}

#[derive(Clone)]
struct LocalSource(text_drag::Drag);

#[derive(Clone)]
struct Outside(text_drag::Drag);

pub fn take_outside(ctx: &Context) -> Option<text_drag::Drag> {
    ctx.data_mut(|d| {
        let cut = d.get_temp::<Outside>(Id::NULL)?;
        d.remove::<Outside>(Id::NULL);
        Some(cut.0)
    })
}

// Called from winit's message hook, outside egui and without holding a borrow
// across DoDragDrop's nested Windows message loop. The pointer may come back.
pub fn export(msg: &MSG) -> bool {
    if msg.wParam & 1 == 0 || unsafe { GetCapture() } != msg.hwnd {
        return false;
    }
    let Some((hwnd, ctx)) = WINDOW.with_borrow(|w| w.clone()) else {
        return false;
    };
    if hwnd.0 != msg.hwnd {
        return false;
    }
    let Some(pos) = client(&ctx, hwnd, msg.pt) else {
        return false;
    };
    if unsafe { GetAsyncKeyState(VK_LBUTTON.into()) } >= 0 {
        return false;
    }
    let Some(drag) = text_drag::export(&ctx, pos) else {
        return false;
    };
    ctx.data_mut(|d| d.insert_temp(Id::NULL, LocalSource(drag.clone())));
    let color = crate::theme::Palette::from_visuals(&ctx.style().visuals)
        .text
        .to_array();
    unsafe { ReleaseCapture() };
    let moved = source::drag(
        &drag.text,
        drag.scale * ctx.pixels_per_point(),
        color,
        drag.editable(),
    )
    .unwrap_or_else(|err| {
        diagnostics::event(format_args!("OLE text drag failed: {err}"));
        false
    });
    // OLE consumes WM_LBUTTONUP. Finish the local pointer gesture exactly once.
    let mut point = msg.pt;
    unsafe { GetCursorPos(&mut point) };
    let release = Release {
        start: pos,
        end: client(&ctx, hwnd, point).unwrap_or(pos),
        outside: unsafe { WindowFromPoint(point) } != hwnd.0,
    };
    ctx.data_mut(|d| {
        // A local target takes ownership in receive and applies both ends together.
        if moved && d.get_temp::<LocalSource>(Id::NULL).is_some() {
            d.insert_temp(Id::NULL, Outside(drag));
        }
        d.remove::<LocalSource>(Id::NULL);
        d.insert_temp(Id::NULL, release);
    });
    ctx.request_repaint();
    true
}

#[derive(Clone, Default)]
struct Targets(Vec<(LayerId, Rect)>);

pub fn reset_targets(ctx: &Context) {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Targets>(Id::NULL).0.clear());
}

pub fn region(ui: &Ui, area: Rect) {
    if !ui.is_enabled()
        || ui.is_sizing_pass()
        || ui.memory(|m| m.any_popup_open() || m.top_modal_layer().is_some())
    {
        return;
    }
    let layer = ui.layer_id();
    let rect = ui
        .ctx()
        .layer_transform_to_global(layer)
        .unwrap_or_default()
        * area.intersect(ui.clip_rect());
    ui.data_mut(|d| {
        d.get_temp_mut_or_default::<Targets>(Id::NULL)
            .0
            .push((layer, rect))
    });
}

#[derive(Clone)]
enum Incoming {
    Files(Pos2, Vec<PathBuf>),
    Text(text_drag::Drag),
}

fn receive(ctx: &Context, hwnd: HWND, event: Event) -> bool {
    let position = |pt: POINTL| client(ctx, hwnd, POINT { x: pt.x, y: pt.y });
    let incoming = match event {
        Event::Leave => None,
        Event::Hover(pt, true) => position(pt).map(|p| Incoming::Files(p, Vec::new())),
        Event::Files(pt, paths) => position(pt).map(|p| Incoming::Files(p, paths)),
        Event::Hover(pt, false) | Event::Text(pt, _, _) => position(pt)
            .filter(|&pos| {
                let layer = ctx.layer_id_at(pos);
                ctx.data_mut(|d| {
                    d.get_temp_mut_or_default::<Targets>(Id::NULL)
                        .0
                        .iter()
                        .any(|(id, rect)| Some(*id) == layer && rect.contains(pos))
                })
            })
            .map(|p| {
                // DoDragDrop may return before the next egui frame consumes the drop.
                let (text, moving) = match event {
                    Event::Text(_, text, moving) => (Some(text), moving),
                    _ => (None, false),
                };
                let local = ctx.data_mut(|d| {
                    let source = d.get_temp::<LocalSource>(Id::NULL)?;
                    if text.is_some() {
                        d.remove::<LocalSource>(Id::NULL);
                    }
                    Some(source.0)
                });
                Incoming::Text(text_drag::Drag::incoming(p, text, local, moving))
            }),
    };
    let accepted = incoming.is_some();
    ctx.data_mut(|d| {
        if let Some(value) = incoming {
            d.insert_temp(Id::NULL, value);
        } else {
            d.remove::<Incoming>(Id::NULL);
        }
    });
    ctx.request_repaint();
    accepted
}

#[derive(Clone)]
struct FilePosition(Pos2);

pub fn file_position(ctx: &Context) -> Option<Pos2> {
    ctx.data(|d| d.get_temp::<FilePosition>(Id::NULL).map(|p| p.0))
}

pub fn input(ctx: &Context, raw: &mut RawInput) {
    ctx.data_mut(|d| {
        d.remove::<FilePosition>(Id::NULL);
        if let Some(release) = d.get_temp::<Release>(Id::NULL) {
            d.remove::<Release>(Id::NULL);
            // The triggering WM_MOUSEMOVE was consumed by our hook. Without it
            // egui can classify a short drag as a click or a double click.
            raw.events.push(egui::Event::PointerMoved(release.start));
            raw.events.push(egui::Event::PointerButton {
                pos: release.end,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: raw.modifiers,
            });
            if release.outside {
                raw.events.push(egui::Event::PointerGone);
            }
        }
        if let Some(Incoming::Files(pos, paths)) = d.get_temp::<Incoming>(Id::NULL) {
            d.insert_temp(Id::NULL, FilePosition(pos));
            if paths.is_empty() {
                raw.hovered_files.push(egui::HoveredFile::default());
            } else {
                d.remove::<Incoming>(Id::NULL);
                raw.dropped_files
                    .extend(paths.into_iter().map(|path| egui::DroppedFile {
                        path: Some(path),
                        ..Default::default()
                    }));
            }
        }
    });
}

pub fn incoming(ctx: &Context) -> Option<text_drag::Drag> {
    ctx.data_mut(|d| {
        let Incoming::Text(drag) = d.get_temp(Id::NULL)? else {
            return None;
        };
        if !drag.text.is_empty() {
            d.remove::<Incoming>(Id::NULL);
        }
        Some(drag)
    })
}
