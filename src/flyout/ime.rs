//! Give Windows the same insertion point that Launchpad paints. The two
//! layouts share one search flyout per UI thread. Other flyouts have no caret.
use std::cell::Cell;
use tiny_skia::{Point, Transform};
use windows::Win32::{
    Foundation::{HWND, LPARAM, POINT, RECT, WPARAM},
    Graphics::Gdi::HBITMAP,
    UI::{
        Input::{Ime::*, KeyboardAndMouse::GetFocus},
        WindowsAndMessaging::*,
    },
};

#[derive(Clone, Copy, PartialEq, Debug)]
struct Caret {
    x: i32,
    y: i32,
    height: i32,
}

fn physical((x, y, h): (f32, f32, f32), (s, ox, oy): (f32, f32, f32), zoom: Transform) -> Caret {
    let mut p = Point::from_xy((x + ox) * s, (y + oy) * s);
    zoom.map_point(&mut p);
    Caret {
        x: p.x.round() as i32,
        y: p.y.round() as i32,
        height: ((h * s * zoom.sy).round() as i32).max(1),
    }
}

thread_local! {
    static SEARCH: Cell<Option<(HWND, Caret)>> = const { Cell::new(None) };
    static OWNER: Cell<Option<(HWND, i32)>> = const { Cell::new(None) };
    static UPDATING: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn place(hwnd: HWND, point: (f32, f32, f32), view: (f32, f32, f32), zoom: Transform) {
    let next = Some((hwnd, physical(point, view, zoom)));
    if SEARCH.replace(next) != next {
        position(hwnd, 1);
    }
}

pub(super) fn event(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) {
    match msg {
        WM_KILLFOCUS | WM_NCDESTROY => {
            if OWNER.get().is_some_and(|(h, _)| h == hwnd) {
                OWNER.set(None);
                unsafe {
                    let _ = DestroyCaret();
                }
            }
            if msg == WM_NCDESTROY && SEARCH.get().is_some_and(|(h, _)| h == hwnd) {
                SEARCH.set(None);
            }
        }
        WM_SETFOCUS | WM_INPUTLANGCHANGE | WM_IME_STARTCOMPOSITION => position(hwnd, 1),
        WM_IME_NOTIFY if matches!(wp.0 as u32, IMN_OPENCANDIDATE | IMN_CHANGECANDIDATE) => {
            position(hwnd, (lp.0 as u32 & 15).max(1));
        }
        _ => {}
    }
}

fn position(hwnd: HWND, lists: u32) {
    let Some((h, c)) = SEARCH.get() else { return };
    // IMM can synchronously send another notification while updating a form.
    if h != hwnd || unsafe { GetFocus() } != h || UPDATING.replace(true) {
        return;
    }
    unsafe {
        let mut bounds = RECT::default();
        if GetClientRect(h, &mut bounds).is_ok() && bounds.right > 0 && bounds.bottom > 0 {
            let p = POINT {
                x: c.x.clamp(0, bounds.right - 1),
                y: c.y.clamp(0, bounds.bottom - 1),
            };
            // CreateCaret starts hidden. Leave blinking to the painted search bar.
            if OWNER.get() != Some((h, c.height))
                && CreateCaret(h, HBITMAP::default(), 1, c.height).is_ok()
            {
                OWNER.set(Some((h, c.height)));
            }
            if OWNER.get().is_some_and(|(owner, _)| owner == h) {
                let _ = SetCaretPos(p.x, p.y);
            }
            let ctx = ImmGetContext(h);
            if !ctx.0.is_null() {
                let _ = ImmSetCompositionWindow(
                    ctx,
                    &COMPOSITIONFORM {
                        dwStyle: CFS_POINT,
                        ptCurrentPos: p,
                        ..Default::default()
                    },
                );
                bounds.top = (p.y - 3).max(0);
                bounds.bottom =
                    p.y.saturating_add(c.height)
                        .saturating_add(5)
                        .min(bounds.bottom);
                for index in 0..4 {
                    if lists & (1 << index) != 0 {
                        let _ = ImmSetCandidateWindow(
                            ctx,
                            &CANDIDATEFORM {
                                dwIndex: index,
                                dwStyle: CFS_EXCLUDE,
                                ptCurrentPos: p,
                                rcArea: bounds,
                            },
                        );
                    }
                }
                let _ = ImmReleaseContext(h, ctx);
            }
        }
    }
    UPDATING.set(false);
}

#[test]
fn search_tracks_the_painted_caret_through_dpi_and_opening_zoom() {
    for s in [1., 1.25, 1.5, 1.75, 2., 3.] {
        let p = physical((30., 7., 18.), (s, 29., 21.), Transform::identity());
        assert_eq!(
            p,
            Caret {
                x: (59. * s).round() as i32,
                y: (28. * s).round() as i32,
                height: (18. * s).round() as i32
            }
        );
    }
    let zoom = Transform::from_row(0.95, 0., 0., 0.95, 20., 10.);
    assert_eq!(
        physical((80., 10., 18.), (2., 20., 10.), zoom),
        Caret {
            x: 210,
            y: 48,
            height: 34
        }
    );
}
