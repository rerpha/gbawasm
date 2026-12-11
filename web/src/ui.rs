//! Wires `static/index.html` to `App`.

use std::cell::RefCell;
use std::future::Future;
use std::rc::Rc;

use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;
use web_sys::{DragEvent, Element, HtmlCanvasElement, HtmlDialogElement, HtmlSelectElement, KeyboardEvent};

use crate::app::*;
use crate::dom::*;
use crate::idb;
use crate::logic::{self, KeyMap};

type Files = Vec<(String, Vec<u8>)>;

fn on_app(app: &Shared, id: &str, ev: &str, f: impl Fn(&mut App) + 'static) {
    let app = app.clone();
    on_id(id, ev, move |_| f(&mut app.borrow_mut()));
}

fn on_app_async<Fut: Future<Output = ()> + 'static>(app: &Shared, id: &str, ev: &str, f: impl Fn(Shared) -> Fut + 'static) {
    let app = app.clone();
    on_id(id, ev, move |_| spawn_local(f(app.clone())));
}

fn on_files(app: &Shared, id: &str, f: impl Fn(&Shared, Files) + 'static) {
    let app = app.clone();
    let f = Rc::new(f);
    let inp = input(id);
    on(&inp.clone(), "change", move |_| {
        let (app, inp, f) = (app.clone(), inp.clone(), f.clone());
        spawn_local(async move {
            let files = read_list(inp.files()).await;
            inp.set_value("");
            f(&app, files);
        });
    });
}

fn select_value(id: &str) -> String {
    el(id).dyn_into::<HtmlSelectElement>().unwrap().value()
}

fn settings_dialog() -> HtmlDialogElement {
    el("settings").dyn_into().unwrap()
}

fn body_class(class: &str, on: Option<bool>) -> bool {
    let list = document().body().unwrap().class_list();
    match on {
        Some(v) => list.toggle_with_force(class, v).unwrap_or(v),
        None => list.toggle(class).unwrap_or(false),
    }
}

#[wasm_bindgen(start)]
pub fn start() {
    std::panic::set_hook(Box::new(|info| {
        web_sys::console::error_1(&info.to_string().into());
        toast(&format!("Emulator crashed: {}", info), "bad");
    }));

    let canvas: HtmlCanvasElement = el("screen").dyn_into().unwrap();
    let app: Shared = Rc::new(RefCell::new(App::new(canvas)));

    restore(&app);
    start_card(&app);
    toolbar(&app);
    settings(&app);
    cart_saves(&app);
    touch_controls(&app);
    keyboard(&app);
    window_events(&app);
    frame_loop(app);
}

fn restore(app: &Shared) {
    let s = app.borrow().settings.clone();
    input("opt-smooth").set_checked(s.smooth);
    input("opt-lcd").set_checked(s.lcd);
    input("opt-boot-bios").set_checked(s.boot_bios);
    input("opt-remember").set_checked(s.remember);
    input("volume").set_value(&s.volume.to_string());
    input("opt-solar").set_value(&s.solar.to_string());
    el("opt-aspect").dyn_into::<HtmlSelectElement>().unwrap().set_value(if s.stretch { "stretch" } else { "3:2" });
    set_class("screen-wrap", "smooth", s.smooth);
    set_class("screen-wrap", "stretch", s.stretch);
    App::render_help(app);

    if let Some(st) = storage() {
        if let (Ok(Some(b64)), name) = (st.get_item(K_BIOS), st.get_item(K_BIOS_NAME).ok().flatten()) {
            if let Some(data) = logic::b64_decode(&b64) {
                let name = name.unwrap_or_else(|| "gba_bios.bin".into());
                app.borrow_mut().set_bios(&name, data, false);
            }
        }
    }

    let app = app.clone();
    spawn_local(async move {
        match idb::open().await {
            Ok(db) => {
                if let Some(t) = idb::get_string(&db, "last/title").await.filter(|t| !t.is_empty()) {
                    set_text("continue-name", &t);
                    show("continue", true);
                }
                app.borrow_mut().db = Some(db);
            }
            Err(_) => web_sys::console::warn_1(&"IndexedDB unavailable: save states disabled".into()),
        }
    });
}

type Demo = (&'static str, &'static str, &'static str, &'static str);
const DEMOS: &[Demo] = &[
    (
        "drift-btn",
        "Skyward Drift",
        "demos/skyward-drift.gba",
        "Skyward Drift: Start/A flies, Left/Right steers, A thrust, B brake, L/R bank-drift",
    ),
    (
        "warden-btn",
        "Star Warden",
        "demos/star-warden.gba",
        "Star Warden: Start/A plays (A fire, B shield-dash); Select opens the 6-channel Sound Deck",
    ),
    (
        "demo-btn",
        "Controller test",
        "test-files/controller.gba",
        "Controller test: every button lights up and plays a note",
    ),
];

async fn run_demo(app: Shared, title: &'static str, url: &'static str, how: &'static str) {
    app.borrow_mut().running = false;
    match fetch_bytes(url).await {
        Some(data) => {
            handle_files(&app, vec![(title.to_string(), data)], false, false);
            toast(how, "");
        }
        None => toast(&format!("{} isn't included in this build", url), "bad"),
    }
}

fn start_card(app: &Shared) {
    // Unlock WebAudio synchronously inside user gestures before async file/fetch work (needed on iOS Safari)
    on_app(app, "step-game", "pointerdown", |a| a.ensure_audio());
    on_id("game-input", "change", |_| set_text("game-status", "Reading file…"));
    on_files(app, "game-input", |app, files| handle_files(app, files, false, true));
    on_app_async(app, "start-btn", "click", |app| {
        app.borrow_mut().ensure_audio();
        App::boot(app, None)
    });
    for &(id, title, url, how) in DEMOS {
        if document().get_element_by_id(id).is_some() {
            on_app_async(app, id, "click", move |app| {
                app.borrow_mut().ensure_audio();
                run_demo(app, title, url, how)
            });
        }
    }
    on_app_async(app, "continue-btn", "click", |app| {
        app.borrow_mut().ensure_audio();
        async move {
            let Some(db) = app.borrow().db.clone() else { return };
            let title = idb::get_string(&db, "last/title").await.unwrap_or_else(|| "Game.gba".into());
            match idb::get_bytes(&db, "last/rom").await {
                Some(rom) => handle_files(&app, vec![(title, rom)], false, false),
                None => toast("Saved game data not found; please load the ROM again", "bad"),
            }
        }
    });
    on_app_async(app, "continue-forget", "click", |app| async move {
        let db = app.borrow().db.clone();
        if let Some(db) = db {
            forget_game(&db).await;
        }
        show("continue", false);
        toast("Forgot the saved game", "");
    });
}

fn toolbar(app: &Shared) {
    on_app(app, "btn-pause", "click", |a| {
        let p = !a.paused;
        a.set_paused(p);
    });
    on_app(app, "btn-reset", "click", |a| {
        if !a.running {
            return;
        }
        a.flush_cart_save(true);
        let boot_bios = a.settings.boot_bios;
        a.gba.reset(boot_bios);
        a.set_paused(false);
        toast("Reset", "");
    });
    on_app(app, "btn-eject", "click", |a| a.eject());
    on_app(app, "btn-fast", "click", |a| {
        a.fast_toggle = !a.fast_toggle;
        set_class("btn-fast", "primary", a.fast_toggle);
    });
    on_app_async(app, "btn-save", "click", save_state);
    on_app_async(app, "btn-load", "click", load_state);
    on_app(app, "volume", "input", |a| {
        a.settings.volume = input("volume").value().parse().unwrap_or(80);
        a.apply_volume();
        a.settings.save();
    });
    on_id("btn-full", "click", |_| {
        if document().fullscreen_element().is_some() {
            document().exit_fullscreen();
        } else if document().fullscreen_enabled() {
            if el("screen-wrap").request_fullscreen().is_err() {
                body_class("immersive", None);
            }
        } else {
            // Fallback for iPhone Safari where Fullscreen API on <div> is unavailable
            body_class("immersive", None);
        }
    });
    on_id("btn-menu", "click", |_| {
        body_class("menu-open", None);
    });
    on_id("screen-wrap", "pointerdown", |_| {
        body_class("menu-open", Some(false));
    });
    on_id("toolbar", "click", |e| {
        let target = e.target().and_then(|t| t.dyn_into::<Element>().ok());
        if target.and_then(|t| t.closest("button").ok().flatten()).is_some() {
            body_class("menu-open", Some(false));
        }
    });
}

fn settings(app: &Shared) {
    for id in ["btn-settings", "btn-settings-top"] {
        let app = app.clone();
        on_id(id, "click", move |_| {
            App::render_keymap(&app);
            let _ = settings_dialog().show_modal();
        });
    }
    on_app(app, "settings-close", "click", |a| {
        a.listening = None;
        settings_dialog().close();
    });
    on_app(app, "opt-smooth", "change", |a| {
        a.settings.smooth = input("opt-smooth").checked();
        set_class("screen-wrap", "smooth", a.settings.smooth);
        a.settings.save();
    });
    on_app(app, "opt-lcd", "change", |a| {
        a.settings.lcd = input("opt-lcd").checked();
        a.gba.lcd_color = a.settings.lcd;
        if a.running {
            a.draw();
        }
        a.settings.save();
    });
    on_app(app, "opt-aspect", "change", |a| {
        a.settings.stretch = select_value("opt-aspect") == "stretch";
        set_class("screen-wrap", "stretch", a.settings.stretch);
        a.settings.save();
    });
    on_app(app, "opt-solar", "input", |a| {
        a.settings.solar = input("opt-solar").value().parse().unwrap_or(120);
        a.gba.bus.cart.set_solar_lux(a.settings.solar);
        a.settings.save();
    });
    on_app(app, "opt-boot-bios", "change", |a| {
        a.settings.boot_bios = input("opt-boot-bios").checked();
        a.settings.save();
    });
    on_app(app, "opt-remember", "change", |a| {
        a.settings.remember = input("opt-remember").checked();
        a.settings.save();
        if !a.settings.remember {
            if let Some(db) = a.db.clone() {
                spawn_local(async move { forget_game(&db).await });
            }
            show("continue", false);
        }
    });
    {
        let app = app.clone();
        on_id("keys-reset", "click", move |_| {
            app.borrow_mut().keymap = KeyMap::default();
            if let Some(st) = storage() {
                let _ = st.remove_item(K_KEYS);
            }
            App::render_keymap(&app);
        });
    }
    on_files(app, "bios-input", |app, files| handle_files(app, files, true, false));
    on_app(app, "forget-bios", "click", |a| {
        if let Some(st) = storage() {
            let _ = st.remove_item(K_BIOS);
            let _ = st.remove_item(K_BIOS_NAME);
        }
        a.bios = None;
        a.gba.use_free_bios();
        set_text("bios-status", "Built-in free BIOS active (optional: load your 16 KB gba_bios.bin)");
        toast("Reverted to built-in BIOS", "");
    });
}

fn cart_saves(app: &Shared) {
    on_app(app, "sav-export", "click", |a| {
        if !a.running {
            return toast("Start a game first to export its .sav", "bad");
        }
        match a.gba.save_data() {
            Some(d) => {
                let base = a.title.as_deref().map(logic::stem).unwrap_or_else(|| "game".into());
                download(&format!("{}.sav", base), d);
            }
            None => toast("This game has not created save data yet", "bad"),
        }
    });
    on_files(app, "sav-import", |app, files| handle_files(app, files, false, false));
    on_app(app, "sav-clear", "click", |a| {
        if !a.running {
            return toast("Start a game first", "bad");
        }
        if window().confirm_with_message("Erase this game's cartridge save (.sav)?").unwrap_or(false) {
            a.gba.format_save();
            a.flush_cart_save(true);
            toast("Cartridge save erased", "");
        }
    });
    on_app(app, "state-export", "click", |a| {
        if !a.running {
            return toast("Start a game first to export a save state", "bad");
        }
        let base = a.title.as_deref().map(logic::stem).unwrap_or_else(|| "game".into());
        let data = a.gba.save_state();
        download(&format!("{}.gbastate", base), &data);
    });
}

fn eval_touch_point(px: f64, py: f64) -> u16 {
    let mut mask = 0u16;

    // 1. 8-way GBA SP Cross D-pad (supports simultaneous diagonals & thumb rolling)
    let dr = el("dpad-pad").get_bounding_client_rect();
    if dr.width() > 0.0 {
        let radius = dr.width() * 0.5;
        let nx = (px - (dr.left() + radius)) / radius;
        let ny = (py - (dr.top() + radius)) / radius;
        mask |= logic::dpad_octant(nx, ny);
    }

    // 2. GBA SP B+A recessed cluster (supports single-thumb B+A chord on the bridge!)
    let br = el("btn-b").get_bounding_client_rect();
    let ar = el("btn-a").get_bounding_client_rect();
    if br.width() > 0.0 && ar.width() > 0.0 {
        let r = br.width() * 0.5;
        mask |= logic::ab_chord(
            px,
            py,
            br.left() + r,
            br.top() + br.height() * 0.5,
            ar.left() + ar.width() * 0.5,
            ar.top() + ar.height() * 0.5,
            r,
        );
    }

    // 3. L, R, START, SELECT pads (generous 8px swipe margin)
    let pads = document().query_selector_all("#touch [data-pad-btn]").unwrap();
    for k in 0..pads.length() {
        let node: Element = pads.item(k).unwrap().dyn_into().unwrap();
        let r = node.get_bounding_client_rect();
        if r.width() > 0.0 && logic::rect_hit(px, py, r.left(), r.top(), r.width(), r.height(), 8.0) {
            if let Some(bit) = node.get_attribute("data-pad-btn").and_then(|v| v.parse::<u16>().ok()) {
                mask |= bit;
            }
        }
    }
    mask
}

fn apply_touch_mask(app: &Shared, mask: u16) {
    if let Ok(mut a) = app.try_borrow_mut() {
        a.touch = mask;
        if mask != 0 && a.running && !a.paused {
            a.ensure_audio();
        }
    }
    let visual = document().query_selector_all("#touch [data-vis-bit]").unwrap();
    for k in 0..visual.length() {
        let node: Element = visual.item(k).unwrap().dyn_into().unwrap();
        let bit: u16 = node.get_attribute("data-vis-bit").and_then(|v| v.parse().ok()).unwrap_or(0);
        let _ = node.class_list().toggle_with_force("held", (mask & bit) != 0);
    }
}

fn touch_controls(app: &Shared) {
    let shown = match storage().and_then(|s| s.get_item("gba-touch").ok().flatten()).as_deref() {
        Some("1") => true,
        Some("0") => false,
        _ => window().navigator().max_touch_points() > 0,
    };
    body_class("touch-on", Some(shown));
    on_id("btn-touch", "click", |_| {
        let shown = body_class("touch-on", None);
        if let Some(st) = storage() {
            let _ = st.set_item("gba-touch", if shown { "1" } else { "0" });
        }
    });

    let touch_el = el("touch");

    // Multi-touch finger tracking via TouchEvent.touches: recomputes the union of
    // all active fingers geometrically on every move, so swiping across D-pad
    // diagonals, B+A chords, or shoulders activates/deactivates with zero lag.
    for ev in ["touchstart", "touchmove", "touchend", "touchcancel"] {
        let app = app.clone();
        on_active(&touch_el, ev, move |e| {
            let Ok(te) = e.dyn_into::<web_sys::TouchEvent>() else { return };
            te.prevent_default();
            body_class("menu-open", Some(false));
            let list = te.touches();
            let mut mask = 0u16;
            for i in 0..list.length() {
                if let Some(t) = list.get(i) {
                    mask |= eval_touch_point(t.client_x() as f64, t.client_y() as f64);
                }
            }
            apply_touch_mask(&app, mask);
        });
    }

    // Desktop mouse / non-touch pointer fallback for testing & stylus/2-in-1 laptops
    let pointers: Rc<RefCell<std::collections::HashMap<i32, (f64, f64)>>> = Rc::new(RefCell::new(Default::default()));
    for ev in ["pointerdown", "pointermove", "pointerup", "pointercancel"] {
        let (app, pointers) = (app.clone(), pointers.clone());
        on_active(&touch_el, ev, move |e| {
            let Ok(pe) = e.dyn_into::<web_sys::PointerEvent>() else { return };
            if pe.pointer_type() == "touch" {
                return; // Handled natively by TouchEvent above
            }
            let pid = pe.pointer_id();
            let (px, py) = (pe.client_x() as f64, pe.client_y() as f64);
            match ev {
                "pointerdown" => {
                    let hit = eval_touch_point(px, py);
                    if hit != 0 {
                        pe.prevent_default();
                        if let Some(t) = pe.target().and_then(|t| t.dyn_into::<Element>().ok()) {
                            let _ = t.set_pointer_capture(pid);
                        }
                        pointers.borrow_mut().insert(pid, (px, py));
                    }
                }
                "pointermove" => {
                    if pointers.borrow().contains_key(&pid) {
                        pe.prevent_default();
                        pointers.borrow_mut().insert(pid, (px, py));
                    } else {
                        return;
                    }
                }
                _ => {
                    if pointers.borrow_mut().remove(&pid).is_none() {
                        return;
                    }
                    pe.prevent_default();
                }
            }
            let mask = pointers.borrow().values().fold(0u16, |acc, &(x, y)| acc | eval_touch_point(x, y));
            apply_touch_mask(&app, mask);
        });
    }
    on(&touch_el, "contextmenu", |e| e.prevent_default());
}

fn keyboard(app: &Shared) {
    let app2 = app.clone();
    on(&window(), "keydown", move |e| {
        let app = &app2;
        let e: KeyboardEvent = e.dyn_into().unwrap();
        let code = e.code();
        let listening = app.borrow().listening;
        if let Some(bit) = listening {
            e.prevent_default();
            {
                let mut a = app.borrow_mut();
                a.listening = None;
                if code != "Escape" {
                    a.keymap.bind(bit, &code);
                    if let Some(st) = storage() {
                        let _ = st.set_item(K_KEYS, &a.keymap.serialize());
                    }
                }
            }
            App::render_keymap(app);
            return;
        }
        if settings_dialog().open() {
            return;
        }
        let running = app.borrow().running;
        match code.as_str() {
            "F5" if running => {
                e.prevent_default();
                spawn_local(save_state(app.clone()));
            }
            "F9" if running => {
                e.prevent_default();
                spawn_local(load_state(app.clone()));
            }
            "Escape" if running => {
                let _ = body_class("immersive", Some(false));
                let mut a = app.borrow_mut();
                let p = !a.paused;
                a.set_paused(p);
            }
            "Tab" if running => {
                e.prevent_default();
                app.borrow_mut().fast_key = true;
            }
            _ => {
                let b = app.borrow().keymap.button_for(&code);
                if let Some(b) = b {
                    if running {
                        e.prevent_default();
                    }
                    let mut a = app.borrow_mut();
                    a.keys |= b;
                    if running && !a.paused {
                        a.ensure_audio();
                    }
                }
            }
        }
    });

    let app2 = app.clone();
    on(&window(), "keyup", move |e| {
        let code = e.dyn_into::<KeyboardEvent>().unwrap().code();
        let mut a = app2.borrow_mut();
        if code == "Tab" {
            a.fast_key = false;
        }
        if let Some(b) = a.keymap.button_for(&code) {
            a.keys &= !b;
        }
    });
}

fn window_events(app: &Shared) {
    let w = window();
    {
        let playing = || document().body().is_some_and(|b| b.class_list().contains("playing"));
        on(&w, "contextmenu", move |e| {
            if playing() {
                e.prevent_default();
            }
        });
        on(&w, "selectstart", move |e| {
            let editable = e.target().and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok()).is_some();
            if playing() && !editable {
                e.prevent_default();
            }
        });
    }
    on(&w, "dragover", |e| {
        e.prevent_default();
        show("drop", true);
    });
    on(&w, "dragleave", |e| {
        let e: DragEvent = e.dyn_into().unwrap();
        if e.client_x() <= 0 || e.client_y() <= 0 || e.related_target().is_none() {
            show("drop", false);
        }
    });
    let app2 = app.clone();
    on(&w, "drop", move |e| {
        e.prevent_default();
        show("drop", false);
        let list = e.dyn_into::<DragEvent>().unwrap().data_transfer().and_then(|d| d.files());
        let app = app2.clone();
        spawn_local(async move {
            let files = read_list(list).await;
            if !files.is_empty() {
                handle_files(&app, files, false, true);
            }
        });
    });

    let last_tap = Rc::new(RefCell::new(-1000.0));
    on_active(&document(), "touchend", move |e| {
        let t = e.time_stamp();
        let field = e
            .target()
            .and_then(|t| t.dyn_into::<Element>().ok())
            .is_some_and(|el| el.closest("input, select, textarea").ok().flatten().is_some());
        if !field && t - *last_tap.borrow() < 450.0 {
            e.prevent_default();
        }
        *last_tap.borrow_mut() = t;
    });
    on_active(&document(), "gesturestart", |e| e.prevent_default());
    on_active(&document(), "dblclick", |e| e.prevent_default());

    let app2 = app.clone();
    on(&w, "blur", move |_| {
        let mut a = app2.borrow_mut();
        a.keys = 0;
        a.touch = 0;
        a.fast_key = false;
    });
    let app2 = app.clone();
    on(&w, "beforeunload", move |_| app2.borrow_mut().flush_cart_save(true));
    let app2 = app.clone();
    on(&document(), "visibilitychange", move |_| {
        let mut a = app2.borrow_mut();
        if document().hidden() {
            a.flush_cart_save(false);
        } else if a.running && !a.paused {
            a.ensure_audio();
        }
    });
}

fn frame_loop(app: Shared) {
    type FrameCb = Closure<dyn FnMut(f64)>;
    let f: Rc<RefCell<Option<FrameCb>>> = Rc::new(RefCell::new(None));
    let g = f.clone();
    *g.borrow_mut() = Some(Closure::new(move |t: f64| {
        if let Ok(mut a) = app.try_borrow_mut() {
            a.frame(t);
        }
        let cb = f.borrow();
        let _ = window().request_animation_frame(cb.as_ref().unwrap().as_ref().unchecked_ref());
    }));
    let _ = window().request_animation_frame(g.borrow().as_ref().unwrap().as_ref().unchecked_ref());
}
