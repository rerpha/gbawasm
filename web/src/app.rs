//! Emulator state in the browser: machine, settings, WebAudio/Canvas output,
//! persistence (localStorage + IndexedDB) and UI actions.

use std::cell::RefCell;
use std::rc::Rc;

use gbawasm_core::keypad::buttons;
use gbawasm_core::{Gba, CYCLES_PER_FRAME};
use wasm_bindgen::prelude::*;
use wasm_bindgen::{Clamped, JsCast};
use wasm_bindgen_futures::spawn_local;
use web_sys::{
    AudioContext, AudioContextOptions, CanvasRenderingContext2d, GainNode, HtmlCanvasElement, HtmlSelectElement,
    IdbDatabase, ImageData,
};

use crate::dom::*;
use crate::idb;
use crate::logic::{self, KeyMap, Kind};

pub(crate) const K_BIOS: &str = "gba-bios";
pub(crate) const K_BIOS_NAME: &str = "gba-bios-name";
pub(crate) const K_KEYS: &str = "gba-keys";
pub(crate) const K_SETTINGS: &str = "gba-settings";

pub(crate) const AUDIO_RATE: f32 = 44100.0;
pub(crate) const AUDIO_MAX_AHEAD: f64 = 0.20;
pub(crate) const AUDIO_LEAD: f64 = 0.05;
const GBA_REFRESH_HZ: f64 = 16_777_216.0 / CYCLES_PER_FRAME as f64; // 59.7275 Hz

#[derive(Clone)]
pub(crate) struct Settings {
    pub(crate) smooth: bool,
    pub(crate) lcd: bool,
    pub(crate) stretch: bool,
    pub(crate) boot_bios: bool,
    pub(crate) volume: u32,
    pub(crate) solar: u8,
    pub(crate) remember: bool,
}

impl Settings {
    pub(crate) fn load() -> Settings {
        let s = storage().and_then(|st| st.get_item(K_SETTINGS).ok().flatten()).unwrap_or_default();
        let get = |k: &str| s.split(';').find_map(|kv| kv.strip_prefix(&format!("{}=", k)).map(str::to_string));
        Settings {
            smooth: get("smooth").as_deref() == Some("1"),
            lcd: get("lcd").as_deref() == Some("1"),
            stretch: get("stretch").as_deref() == Some("1"),
            boot_bios: get("boot_bios").as_deref() == Some("1"),
            volume: get("volume").and_then(|v| v.parse().ok()).unwrap_or(80),
            solar: get("solar").and_then(|v| v.parse().ok()).unwrap_or(120),
            remember: get("remember").as_deref() != Some("0"),
        }
    }

    pub(crate) fn save(&self) {
        let s = format!(
            "smooth={};lcd={};stretch={};boot_bios={};volume={};solar={};remember={}",
            self.smooth as u8,
            self.lcd as u8,
            self.stretch as u8,
            self.boot_bios as u8,
            self.volume,
            self.solar,
            self.remember as u8
        );
        if let Some(st) = storage() {
            let _ = st.set_item(K_SETTINGS, &s);
        }
    }
}

pub(crate) struct App {
    pub(crate) gba: Gba,
    pub(crate) bios: Option<(String, Vec<u8>)>,
    pub(crate) rom: Option<(String, Vec<u8>)>,
    pub(crate) save_key: Option<String>,
    pub(crate) title: Option<String>,
    pub(crate) running: bool,
    pub(crate) paused: bool,
    pub(crate) keys: u16,
    pub(crate) touch: u16,
    pub(crate) keymap: KeyMap,
    pub(crate) listening: Option<u16>,
    pub(crate) fast_key: bool,
    pub(crate) fast_toggle: bool,
    pub(crate) settings: Settings,
    pub(crate) frame_buf: Vec<u8>,
    pub(crate) audio_buf: Vec<i16>,
    pub(crate) audio: Option<(AudioContext, GainNode)>,
    pub(crate) audio_time: f64,
    pub(crate) last_time: f64,
    pub(crate) acc: f64,
    pub(crate) fps_frames: u32,
    pub(crate) fps_time: f64,
    pub(crate) emu_ms: f64,
    pub(crate) save_timer: u32,
    pub(crate) db: Option<IdbDatabase>,
    pub(crate) canvas: HtmlCanvasElement,
    pub(crate) ctx: CanvasRenderingContext2d,
}

pub(crate) type Shared = Rc<RefCell<App>>;

impl App {
    pub(crate) fn new(canvas: HtmlCanvasElement) -> App {
        let ctx: CanvasRenderingContext2d = canvas.get_context("2d").unwrap().unwrap().dyn_into().unwrap();
        let keymap = storage().and_then(|s| s.get_item(K_KEYS).ok().flatten()).map(|s| KeyMap::parse(&s)).unwrap_or_default();
        let settings = Settings::load();
        let mut gba = Gba::new();
        gba.lcd_color = settings.lcd;
        App {
            gba,
            bios: None,
            rom: None,
            save_key: None,
            title: None,
            running: false,
            paused: false,
            keys: 0,
            touch: 0,
            keymap,
            listening: None,
            fast_key: false,
            fast_toggle: false,
            settings,
            frame_buf: vec![],
            audio_buf: vec![],
            audio: None,
            audio_time: 0.0,
            last_time: 0.0,
            acc: 0.0,
            fps_frames: 0,
            fps_time: 0.0,
            emu_ms: 0.0,
            save_timer: 0,
            db: None,
            canvas,
            ctx,
        }
    }

    #[inline]
    pub(crate) fn is_fast(&self) -> bool {
        self.fast_key || self.fast_toggle
    }

    // ---------------------------------------------------------- audio/video
    pub(crate) fn ensure_audio(&mut self) {
        if self.audio.is_none() {
            // iOS 17+: set navigator.audioSession.type = "playback" so game audio plays even with silent switch on
            if let Ok(session) = js_sys::Reflect::get(&window().navigator(), &JsValue::from_str("audioSession")) {
                if !session.is_undefined() && !session.is_null() {
                    let _ = js_sys::Reflect::set(&session, &JsValue::from_str("type"), &JsValue::from_str("playback"));
                }
            }
            let opts = AudioContextOptions::new();
            opts.set_sample_rate(AUDIO_RATE);
            let ctx = AudioContext::new_with_context_options(&opts).or_else(|_| AudioContext::new());
            if let Ok(ctx) = ctx {
                if let Ok(gain) = ctx.create_gain() {
                    let _ = gain.connect_with_audio_node(&ctx.destination());
                    // Kick WebKit's audio thread inside the gesture with a 1-sample silent buffer
                    if let Ok(sil) = ctx.create_buffer(1, 1, ctx.sample_rate()) {
                        if let Ok(src) = ctx.create_buffer_source() {
                            src.set_buffer(Some(&sil));
                            let _ = src.connect_with_audio_node(&gain);
                            let _ = src.start();
                        }
                    }
                    self.audio = Some((ctx, gain));
                    self.apply_volume();
                }
            }
        }
        if let Some((ctx, _)) = &self.audio {
            let _ = ctx.resume();
        }
    }

    pub(crate) fn apply_volume(&self) {
        if let Some((_, gain)) = &self.audio {
            let v = self.settings.volume as f32 / 100.0;
            gain.gain().set_value(v * v);
        }
    }

    pub(crate) fn push_audio(&mut self) {
        self.audio_buf.clear();
        self.gba.take_audio(&mut self.audio_buf);
        let Some((ctx, gain)) = &self.audio else { return };
        let frames = self.audio_buf.len() / 2;
        if frames == 0 || self.is_fast() {
            return;
        }
        let t = ctx.current_time();
        if self.audio_time < t + 0.01 {
            self.audio_time = t + AUDIO_LEAD;
        }
        if self.audio_time > t + AUDIO_MAX_AHEAD {
            return;
        }
        let Ok(buf) = ctx.create_buffer(2, frames as u32, AUDIO_RATE) else { return };
        let (mut l, mut r) = (Vec::with_capacity(frames), Vec::with_capacity(frames));
        for &[sl, sr] in self.audio_buf.as_chunks::<2>().0 {
            l.push(sl as f32 / 32768.0);
            r.push(sr as f32 / 32768.0);
        }
        let _ = buf.copy_to_channel(&l, 0);
        let _ = buf.copy_to_channel(&r, 1);
        let Ok(src) = ctx.create_buffer_source() else { return };
        src.set_buffer(Some(&buf));
        if src.connect_with_audio_node(gain).is_ok() {
            let _ = src.start_with_when(self.audio_time);
            self.audio_time += frames as f64 / AUDIO_RATE as f64;
        }
    }

    pub(crate) fn draw(&mut self) {
        self.gba.lcd_color = self.settings.lcd;
        let (w, h) = self.gba.render(&mut self.frame_buf);
        if self.canvas.width() != w || self.canvas.height() != h {
            self.canvas.set_width(w);
            self.canvas.set_height(h);
        }
        if let Ok(img) = ImageData::new_with_u8_clamped_array_and_sh(Clamped(&self.frame_buf), w, h) {
            let _ = self.ctx.put_image_data(&img, 0.0, 0.0);
        }
    }

    // ---------------------------------------------------------- input
    pub(crate) fn poll_gamepad(&self) -> u16 {
        let Ok(pads) = window().navigator().get_gamepads() else { return 0 };
        let mut mask = 0u16;
        let mut names = vec![];
        for p in pads.iter() {
            let Ok(gp) = p.dyn_into::<web_sys::Gamepad>() else { continue };
            names.push(gp.id());
            for (i, btn) in gp.buttons().iter().enumerate() {
                if let Ok(btn) = btn.dyn_into::<web_sys::GamepadButton>() {
                    if btn.pressed() {
                        mask |= logic::gamepad_button(i).unwrap_or(0);
                    }
                }
            }
            let axes = gp.axes();
            if axes.length() >= 2 {
                let x = axes.get(0).as_f64().unwrap_or(0.0);
                let y = axes.get(1).as_f64().unwrap_or(0.0);
                mask |= logic::stick_to_dpad(x, y);
            }
        }
        if !names.is_empty() {
            set_text("gamepad-status", &format!("Connected: {}", names.join(", ")));
        }
        mask
    }

    // ---------------------------------------------------------- frame loop
    pub(crate) fn frame(&mut self, t: f64) {
        let dt = (t - self.last_time).min(100.0);
        self.last_time = t;
        if !self.running || self.paused {
            return;
        }

        let held = self.poll_gamepad() | self.keys | self.touch;
        self.gba.set_buttons(held);
        self.gba.bus.cart.rtc = rtc_now();

        let frame_ms = 1000.0 / GBA_REFRESH_HZ;
        self.acc += dt;
        let fast = self.is_fast();
        let budget = if fast { 4 } else { 2 };
        let mut n = 0;
        while (self.acc >= frame_ms || (fast && n < budget)) && n < budget {
            let t0 = now();
            self.gba.run_frame();
            self.emu_ms += now() - t0;
            self.acc = (self.acc - frame_ms).max(0.0);
            n += 1;
            self.fps_frames += 1;
        }
        if n == budget {
            self.acc = 0.0;
        }
        if n > 0 {
            self.draw();
            self.push_audio();
        }

        if t - self.fps_time >= 1000.0 {
            let fps = self.fps_frames as f64 * 1000.0 / (t - self.fps_time);
            let ms = if self.fps_frames > 0 { self.emu_ms / self.fps_frames as f64 } else { 0.0 };
            set_text("fps", &format!("{:.0} fps · {:.1} ms/frame{}", fps, ms, if fast { " · ⏩" } else { "" }));
            self.fps_frames = 0;
            self.emu_ms = 0.0;
            self.fps_time = t;
        }

        self.save_timer += 1;
        if self.save_timer >= 90 {
            self.save_timer = 0;
            self.flush_cart_save(false);
        }
    }

    // ---------------------------------------------------------- BIOS & Saves
    pub(crate) fn set_bios(&mut self, name: &str, data: Vec<u8>, persist: bool) -> bool {
        if let Err(e) = self.gba.load_bios(&data) {
            toast(&format!("BIOS rejected: {}", e), "bad");
            return false;
        }
        set_text("bios-status", &format!("{} (16 KB custom BIOS)", name));
        if persist {
            if let Some(st) = storage() {
                let _ = st.set_item(K_BIOS, &logic::b64_encode(&data));
                let _ = st.set_item(K_BIOS_NAME, name);
            }
        }
        self.bios = Some((name.to_string(), data));
        true
    }

    pub(crate) fn flush_cart_save(&mut self, force: bool) {
        if !(self.gba.save_take_dirty() || force) {
            return;
        }
        let (Some(key), Some(db), Some(bytes)) = (self.save_key.clone(), self.db.clone(), self.gba.save_data().map(|s| s.to_vec())) else {
            return;
        };
        spawn_local(async move {
            if idb::put_bytes(&db, &key, &bytes).await.is_err() {
                toast("Could not persist cartridge save", "bad");
            }
        });
    }

    // ---------------------------------------------------------- lifecycle
    pub(crate) async fn boot(app: Shared, override_sav: Option<Vec<u8>>) {
        let (rom_pair, bios_pair, boot_bios, lcd, solar, db) = {
            let a = app.borrow();
            let Some(r) = a.rom.clone() else { return };
            (r, a.bios.clone(), a.settings.boot_bios, a.settings.lcd, a.settings.solar, a.db.clone())
        };
        let (name, rom_bytes) = rom_pair;
        let save_key = logic::save_key_for_rom(&rom_bytes);
        let is_mb = logic::ext(&name) == "mb";

        // Load stored .sav from IndexedDB BEFORE Frame 1 executes so boot-time save checks see it!
        let initial_sav = match override_sav {
            Some(s) => Some((s, true)),
            None => match &db {
                Some(db) => idb::get_bytes(db, &save_key).await.map(|s| (s, false)),
                None => None,
            },
        };

        let mut a = app.borrow_mut();
        a.gba = Gba::new();
        a.gba.lcd_color = lcd;
        if let Some((_, b)) = &bios_pair {
            let _ = a.gba.load_bios(b);
        }
        if let Err(e) = a.gba.load_rom(&rom_bytes, is_mb, boot_bios) {
            toast(&format!("Cannot load ROM: {}", e), "bad");
            return;
        }
        a.save_key = Some(save_key);
        if let Some((sav, persist_now)) = initial_sav {
            let _ = a.gba.load_save_data(&sav);
            if persist_now {
                a.flush_cart_save(true);
            }
        }
        a.gba.bus.cart.rtc = rtc_now();
        if a.gba.bus.cart.header.game_code[..3] == *b"U3I" {
            a.gba.bus.cart.set_solar_lux(solar);
        }
        a.title = Some(name.clone());
        a.running = true;
        a.paused = false;
        a.keys = 0;
        a.touch = 0;
        a.fast_key = false;
        a.audio_time = 0.0;
        a.ensure_audio();
        show("start", false);
        show("toolbar", true);
        let _ = document().body().unwrap().class_list().add_1("playing");
        show("paused", false);
        set_text("btn-pause", "⏸ Pause");
        document().set_title(&format!("{} — gbawasm", name));
        toast(&format!("Starting {}", name), "ok");
        drop(a);
        refresh_slot_labels(&app);
    }

    pub(crate) fn eject(&mut self) {
        self.flush_cart_save(true);
        self.running = false;
        self.gba = Gba::new();
        if let Some((_, b)) = &self.bios {
            let _ = self.gba.load_bios(b);
        }
        self.rom = None;
        self.save_key = None;
        self.title = None;
        self.fast_toggle = false;
        set_class("btn-fast", "primary", false);
        set_class("step-game", "done", false);
        set_text("game-status", "Drop a .gba / .zip / .agb / .mb ROM (or .sav save file), or pick one here");
        set_disabled("start-btn", true);
        show("start", true);
        show("toolbar", false);
        let _ = document().body().unwrap().class_list().remove_3("playing", "menu-open", "immersive");
        show("paused", false);
        set_text("fps", "");
        document().set_title("gbawasm — Game Boy Advance emulator in your browser");
        self.ctx.set_fill_style_str("#000");
        self.ctx.fill_rect(0.0, 0.0, self.canvas.width() as f64, self.canvas.height() as f64);
    }

    pub(crate) fn set_paused(&mut self, p: bool) {
        if !self.running {
            return;
        }
        self.paused = p;
        show("paused", p);
        set_text("btn-pause", if p { "▶ Resume" } else { "⏸ Pause" });
        if let Some((ctx, _)) = &self.audio {
            let _ = if p { ctx.suspend() } else { ctx.resume() };
        }
    }

    pub(crate) fn state_key(&self, slot: &str) -> String {
        format!("state/{}/{}", self.save_key.as_deref().unwrap_or("rom"), slot)
    }

    pub(crate) fn render_keymap(app: &Shared) {
        let tbody = el("keymap");
        tbody.set_inner_html("");
        let a = app.borrow();
        for (bit, name) in logic::BUTTONS {
            let tr = document().create_element("tr").unwrap();
            let td1 = document().create_element("td").unwrap();
            td1.set_text_content(Some(name));
            let td2 = document().create_element("td").unwrap();
            let b = document().create_element("button").unwrap();
            b.set_class_name(if a.listening == Some(bit) { "btn listening" } else { "btn" });
            let label = if a.listening == Some(bit) {
                "Press a key…".to_string()
            } else {
                logic::key_label(a.keymap.key_for(bit))
            };
            b.set_text_content(Some(&label));
            let app2 = app.clone();
            on(&b, "click", move |_| {
                app2.borrow_mut().listening = Some(bit);
                App::render_keymap(&app2);
            });
            td2.append_child(&b).unwrap();
            tr.append_child(&td1).unwrap();
            tr.append_child(&td2).unwrap();
            tbody.append_child(&tr).unwrap();
        }
        drop(a);
        App::render_help(app);
    }

    pub(crate) fn render_help(app: &Shared) {
        let a = app.borrow();
        let k = |b: u16| logic::key_label(a.keymap.key_for(b));
        let html = format!(
            "<span><kbd>{}</kbd><kbd>{}</kbd><kbd>{}</kbd><kbd>{}</kbd> D-pad</span>\
             <span><kbd>{}</kbd> A <kbd>{}</kbd> B</span>\
             <span><kbd>{}</kbd>/<kbd>{}</kbd> L/R</span>\
             <span><kbd>{}</kbd> Start <kbd>{}</kbd> Select</span>\
             <span><kbd>F5</kbd> save <kbd>F9</kbd> load <kbd>Esc</kbd> pause <kbd>Tab</kbd> fast-forward</span>\
             <span>Gamepads work too.</span>",
            k(buttons::UP),
            k(buttons::DOWN),
            k(buttons::LEFT),
            k(buttons::RIGHT),
            k(buttons::A),
            k(buttons::B),
            k(buttons::L),
            k(buttons::R),
            k(buttons::START),
            k(buttons::SELECT),
        );
        el("help").set_inner_html(&html);
    }
}

pub(crate) fn refresh_slot_labels(app: &Shared) {
    let (prefix, db) = {
        let a = app.borrow();
        let Some(db) = a.db.clone() else { return };
        (a.save_key.clone().unwrap_or_else(|| "rom".into()), db)
    };
    spawn_local(async move {
        let options = el("slot").query_selector_all("option").unwrap();
        for idx in 0..4u32 {
            let slot_num = idx + 1;
            let has = idb::get_bytes(&db, &format!("state/{}/{}", prefix, slot_num)).await.is_some();
            if let Some(opt) = options.item(idx) {
                opt.set_text_content(Some(&if has { format!("Slot {} ●", slot_num) } else { format!("Slot {}", slot_num) }));
            }
        }
    });
}

// ------------------------------------------------------------------ actions
pub(crate) async fn save_state(app: Shared) {
    let (key, data, db) = {
        let mut a = app.borrow_mut();
        if !a.running {
            return;
        }
        let slot = el("slot").dyn_into::<HtmlSelectElement>().unwrap().value();
        (a.state_key(&slot), a.gba.save_state(), a.db.clone())
    };
    let Some(db) = db else { return toast("Save states need IndexedDB (unavailable)", "bad") };
    match idb::put_bytes(&db, &key, &data).await {
        Ok(()) => {
            refresh_slot_labels(&app);
            toast(&format!("Saved to slot {}", key.rsplit('/').next().unwrap_or("?")), "ok");
        }
        Err(_) => toast("Saving failed (storage full?)", "bad"),
    }
}

pub(crate) async fn load_state(app: Shared) {
    let (key, db) = {
        let a = app.borrow();
        if !a.running {
            return;
        }
        let slot = el("slot").dyn_into::<HtmlSelectElement>().unwrap().value();
        (a.state_key(&slot), a.db.clone())
    };
    let Some(db) = db else { return };
    match idb::get_bytes(&db, &key).await {
        None => toast("That slot is empty", "bad"),
        Some(data) => {
            let mut a = app.borrow_mut();
            match a.gba.load_state(&data) {
                Ok(()) => {
                    a.audio_time = 0.0;
                    a.draw();
                    toast(&format!("Loaded slot {}", key.rsplit('/').next().unwrap_or("?")), "ok");
                }
                Err(e) => toast(&format!("Can't load state: {}", e), "bad"),
            }
        }
    }
}

pub(crate) fn remember_game(app: &Shared, name: &str, data: &[u8]) {
    let Some(db) = app.borrow().db.clone() else { return };
    if data.len() > 64 * 1024 * 1024 {
        return;
    }
    let name = name.to_string();
    let arr = js_sys::Uint8Array::from(data);
    spawn_local(async move {
        if idb::put(&db, "last/rom", &arr.into()).await.is_ok() {
            let _ = idb::put(&db, "last/title", &JsValue::from_str(&name)).await;
        }
    });
}

pub(crate) async fn forget_game(db: &IdbDatabase) {
    let _ = idb::delete(db, "last/rom").await;
    let _ = idb::delete(db, "last/title").await;
}

pub(crate) fn handle_files(app: &Shared, files: Vec<(String, Vec<u8>)>, force_bios: bool, remember_it: bool) {
    let mut expanded = Vec::with_capacity(files.len());
    for (name, data) in files {
        if data.starts_with(b"PK\x03\x04") || logic::ext(&name) == "zip" {
            match logic::unpack_zip(&data) {
                Ok(entries) => expanded.extend(entries),
                Err(e) => {
                    toast(&format!("{}: {}", name, e), "bad");
                    return;
                }
            }
        } else {
            expanded.push((name, data));
        }
    }

    let mut picked_rom: Option<(String, Vec<u8>)> = None;
    let mut pending_sav: Option<(String, Vec<u8>)> = None;

    for (name, data) in expanded {
        let kind = if force_bios { Kind::Bios } else { logic::classify(&name, &data) };
        match kind {
            Kind::Bios => {
                let mut a = app.borrow_mut();
                if a.set_bios(&name, data, true) {
                    toast(&format!("Custom BIOS loaded: {}", name), "ok");
                }
            }
            Kind::Save => pending_sav = Some((name, data)),
            Kind::State => {
                let mut a = app.borrow_mut();
                if !a.running {
                    toast("Start the game first, then drop its save state", "bad");
                } else {
                    match a.gba.load_state(&data) {
                        Ok(()) => {
                            a.audio_time = 0.0;
                            a.draw();
                            toast("Save state loaded", "ok");
                        }
                        Err(e) => toast(&format!("Can't load state: {}", e), "bad"),
                    }
                }
            }
            Kind::Game => picked_rom = Some((name, data)),
        }
    }

    let parsed_sav = match pending_sav {
        Some((sav_name, sav_bytes)) => match logic::import_save(&sav_bytes) {
            Ok(raw) => Some((sav_name, raw)),
            Err(e) => {
                toast(&format!("{}: {}", sav_name, e), "bad");
                None
            }
        },
        None => None,
    };

    if let Some((name, rom_bytes)) = picked_rom {
        if rom_bytes.len() < 4 {
            toast(&format!("{}: file is too small to be a GBA ROM", name), "bad");
            return;
        }
        if remember_it && app.borrow().settings.remember {
            remember_game(app, &name, &rom_bytes);
        }
        set_text("game-status", &name);
        set_class("step-game", "done", true);
        set_disabled("start-btn", false);
        app.borrow_mut().rom = Some((name, rom_bytes));
        let override_sav = parsed_sav.map(|(_, raw)| raw);
        spawn_local(App::boot(app.clone(), override_sav));
        return;
    }

    if let Some((sav_name, raw)) = parsed_sav {
        let mut a = app.borrow_mut();
        if !a.running {
            toast("Load the ROM first (or drop ROM + .sav together)", "bad");
        } else if let Err(e) = a.gba.load_save_data(&raw) {
            toast(&format!("{}: {}", sav_name, e), "bad");
        } else {
            a.flush_cart_save(true);
            toast(&format!("Save {} imported — resetting game", sav_name), "ok");
            let boot_bios = a.settings.boot_bios;
            a.gba.reset(boot_bios);
        }
    }
}
