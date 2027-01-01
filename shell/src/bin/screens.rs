//! Renderizza le schermate della shell in PNG 720x1280 (risoluzione del Lumia 735)
//! con il renderer software, senza display. Uso: cheip-screens <cartella>

use cheip_shell::controller;
use cheip_shell::*;
use chrono::NaiveDate;
use slint::platform::software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType, SoftwareRenderer};
use slint::platform::{Platform, WindowAdapter, WindowEvent};
use slint::ComponentHandle;
use slint::Model;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

// CHEIP_W / CHEIP_H: another screen size (pixels at scale 2)
fn w_px() -> u32 { std::env::var("CHEIP_W").ok().and_then(|v| v.parse().ok()).unwrap_or(720) }
fn h_px() -> u32 { std::env::var("CHEIP_H").ok().and_then(|v| v.parse().ok()).unwrap_or(1280) }

struct Headless {
    window: Rc<MinimalSoftwareWindow>,
    clock: Rc<Cell<Duration>>,
}

impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.window.clone())
    }
    fn duration_since_start(&self) -> Duration {
        self.clock.get()
    }
}

struct Ctx {
    window: Rc<MinimalSoftwareWindow>,
    clock: Rc<Cell<Duration>>,
    out: String,
    frames: Vec<image::RgbImage>,
}

impl Ctx {
    fn advance(&self, ms: u64) {
        let steps = (ms / 16).max(1);
        for n in 0..steps {
            self.clock.set(self.clock.get() + Duration::from_millis(ms / steps));
            slint::platform::update_timers_and_animations();
            // a page that has just been asked for is made when it is drawn,
            // as on the phone: without this it only existed at the picture
            if n < 2 {
                self.window.request_redraw();
                let mut buf = vec![PremultipliedRgbaColor::default(); (w_px() * h_px()) as usize];
                self.window.draw_if_needed(|r| { r.render(&mut buf, w_px() as usize); });
            }
        }
    }

    /// Scroll what is right of the middle (the page, not the list beside it)
    fn wheel(&self, by: f32) {
        let position = slint::LogicalPosition::new(w_px() as f32 * 0.75 / 2.0, h_px() as f32 / 4.0);
        self.window.dispatch_event(WindowEvent::PointerScrolled { position, delta_x: 0.0, delta_y: by });
        self.advance(700);
    }

    fn shot(&mut self, name: &str) {
        self.window.request_redraw();
        let mut buf = vec![PremultipliedRgbaColor::default(); (w_px() * h_px()) as usize];
        self.window.draw_if_needed(|r| {
            r.render(&mut buf, w_px() as usize);
            same_in_strips(r, &buf, name);
        });
        let mut img = image::RgbImage::new(w_px(), h_px());
        for (i, p) in buf.iter().enumerate() {
            img.put_pixel(i as u32 % w_px(), i as u32 / w_px(), image::Rgb([p.red, p.green, p.blue]));
        }
        let path = format!("{}/{:02}-{name}.png", self.out, self.frames.len() + 1);
        img.save(&path).expect("salvataggio PNG");
        println!("{path}");
        self.frames.push(img);
    }
}

/// Phones without a GPU draw a frame in strips, on every core of the processor
/// (vendor/i-slint-renderer-software-1.19.1/recorded.rs): it has to be the
/// picture that `render` draws, to the last pixel
fn same_in_strips(r: &SoftwareRenderer, drawn: &[PremultipliedRgbaColor], name: &str) {
    const LINES: usize = 16;
    let w = w_px() as usize;
    let frame = r.record(w, h_px() as usize).expect("a frame to draw");
    let mut buf = vec![PremultipliedRgbaColor::default(); drawn.len()];
    let strips = std::sync::Mutex::new(buf.chunks_mut(LINES * w).enumerate());
    std::thread::scope(|s| {
        for _ in 0..3 {
            s.spawn(|| loop {
                let Some((i, strip)) = strips.lock().unwrap().next() else { return };
                frame.draw_lines(i * LINES, strip, w);
            });
        }
    });
    let bytes = |p: &PremultipliedRgbaColor| [p.red, p.green, p.blue, p.alpha];
    let other: Vec<usize> = (0..drawn.len()).filter(|&i| bytes(&buf[i]) != bytes(&drawn[i])).collect();
    if let Some(&i) = other.first() {
        panic!("{name}: {} pixels are different in strips, the first at {}, {}: {:?}, not {:?}", other.len(), i % w, i / w, bytes(&buf[i]), bytes(&drawn[i]));
    }
}

fn sh(cmd: &str, args: &[&str]) -> bool {
    std::process::Command::new(cmd).args(args).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

/// Home finta con media veri: immagini, video, musica con tag, PDF, DOCX
fn demo_home(home: &std::path::Path) {
    use std::io::Write;
    let _ = std::fs::remove_dir_all(home);
    for d in ["Documents", "Downloads", "Pictures", "Movies", "Music"] {
        std::fs::create_dir_all(home.join(d)).unwrap();
    }
    // Immagini astratte generate: niente foto vere
    let palette = [(198, 255, 61), (255, 122, 26), (61, 169, 255), (255, 79, 163), (177, 140, 255), (40, 40, 40), (255, 210, 60), (60, 220, 170), (230, 230, 230)];
    for (i, (r, g, b)) in palette.iter().enumerate() {
        let img = image::RgbImage::from_fn(600, 600, |x, y| {
            let t = ((x as f32 / 600.0) + (y as f32 / 600.0)) / 2.0;
            let ring = (((x as f32 - 300.0).powi(2) + (y as f32 - 300.0).powi(2)).sqrt() / (40.0 + i as f32 * 8.0)) as u32 % 2;
            let k = if ring == 0 { 1.0 } else { 0.55 };
            image::Rgb([(*r as f32 * k * (1.0 - t * 0.5)) as u8, (*g as f32 * k * (1.0 - t * 0.5)) as u8, (*b as f32 * k * (1.0 - t * 0.5)) as u8])
        });
        img.save(home.join(format!("Pictures/IMG_2026112{}_{:02}.jpg", i % 5, i))).unwrap();
    }
    let movies = home.join("Movies");
    for (name, src, d) in [("Sunset test.mp4", "mandelbrot=size=640x360:rate=15", "4"), ("Bars.mp4", "smptehdbars=size=640x360:rate=15", "75"), ("Life.mp4", "life=size=640x360:rate=15:mold=10:ratio=0.2", "12"), ("Pattern.mp4", "testsrc2=size=640x360:rate=15", "203")] {
        let out = movies.join(name);
        sh("ffmpeg", &["-y", "-f", "lavfi", "-i", src, "-t", d, "-c:v", "mpeg4", "-q:v", "8", out.to_str().unwrap()]);
    }
    let cover = home.join("cover.png");
    image::RgbImage::from_fn(400, 400, |x, y| {
        let v = ((x / 50 + y / 50) % 2) as u8;
        if v == 0 { image::Rgb([198, 255, 61]) } else { image::Rgb([20, 20, 20]) }
    })
    .save(&cover)
    .unwrap();
    let music = home.join("Music");
    for (i, (title, artist, secs)) in [("Night Drive", "Second Dream", "214"), ("Lake Maggiore", "Second Dream", "187"), ("Overtake", "Cheip", "163"), ("Garage Loop", "Cheip", "241")].iter().enumerate() {
        let out = music.join(format!("{:02} {title}.flac", i + 1));
        let mut args = vec!["-y", "-f", "lavfi", "-i", "anullsrc=r=22050:cl=mono"];
        if i < 2 {
            args.extend(["-i", cover.to_str().unwrap(), "-map", "0:a", "-map", "1:v", "-disposition:v", "attached_pic"]);
        }
        let t = format!("title={title}");
        let a = format!("artist={artist}");
        args.extend(["-t", secs, "-metadata", &t, "-metadata", &a, out.to_str().unwrap()]);
        sh("ffmpeg", &args);
    }
    let _ = std::fs::remove_file(&cover);
    // PDF con testo, creato con MuPDF
    let page = home.join("page.txt");
    std::fs::write(&page, "%%MediaBox 0 0 360 500\n%%Font F1 Helvetica\nBT /F1 26 Tf 30 430 Td (Cheip OS) Tj ET\nBT /F1 13 Tf 30 400 Td (Installation guide for MSM8x26 Lumias) Tj ET\nBT /F1 11 Tf 30 360 Td (1. Back up the eMMC in mass storage mode) Tj ET\nBT /F1 11 Tf 30 340 Td (2. Boot menu, BootShim, lk2nd) Tj ET\nBT /F1 11 Tf 30 320 Td (3. Write the Cheip OS image) Tj ET\n").unwrap();
    sh("mutool", &["create", "-o", home.join("Documents/Cheip OS install guide.pdf").to_str().unwrap(), page.to_str().unwrap(), page.to_str().unwrap()]);
    sh("mutool", &["create", "-o", home.join("Downloads/lk2nd-notes.pdf").to_str().unwrap(), page.to_str().unwrap()]);
    let _ = std::fs::remove_file(&page);
    let docx = home.join("Documents/Client brief.docx");
    let mut z = zip::ZipWriter::new(std::fs::File::create(&docx).unwrap());
    z.start_file("word/document.xml", zip::write::SimpleFileOptions::default()).unwrap();
    z.write_all(b"<w:document><w:body><w:p><w:r><w:t>Client brief</w:t></w:r></w:p><w:p><w:r><w:t>Build a launcher with round minimal icons, ChromeOS style.</w:t></w:r></w:p><w:p><w:r><w:t>Files app with gallery, video and music player.</w:t></w:r></w:p></w:body></w:document>").unwrap();
    z.finish().unwrap();
    std::fs::write(home.join("Documents/groceries.txt"), "Milk\nBread\nCat food\n").unwrap();
    std::fs::write(home.join("Downloads/firmware.zip"), vec![0u8; 3_400_000]).unwrap();
    std::fs::write(home.join("Downloads/Speed Launcher.apk"), cheip_shell::apk::demo_apk("org.cheipstudio.speedlauncher", "2.4.0", 24, 26)).unwrap();
}

fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| "screens".into());
    std::fs::create_dir_all(&out).unwrap();
    for e in std::fs::read_dir(&out).unwrap().flatten() {
        if e.path().extension().map(|x| x == "png").unwrap_or(false) {
            let _ = std::fs::remove_file(e.path());
        }
    }

    let home = std::env::temp_dir().join("cheip-demo-home");
    demo_home(&home);
    std::env::set_var("HOME", &home);
    std::env::set_var("XDG_CACHE_HOME", home.join(".cache"));
    std::env::set_var("CHEIP_AUDIO_SINK", "fakesink");

    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    let clock = Rc::new(Cell::new(Duration::ZERO));
    slint::platform::set_platform(Box::new(Headless { window: window.clone(), clock: clock.clone() })).unwrap();
    let mut ctx = Ctx { window: window.clone(), clock, out: out.clone(), frames: vec![] };

    let ui = AppWindow::new().unwrap();
    // CHEIP_LANG=it: the screens in another language
    if let Ok(l) = std::env::var("CHEIP_LANG") {
        cheip_shell::i18n::set(&l);
    }
    let splash = std::env::var("CHEIP_SPLASH").is_ok();
    ui.global::<Shell>().set_show_splash(splash);
    ui.show().unwrap();
    window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 2.0 });
    window.set_size(slint::PhysicalSize::new(w_px(), h_px()));

    let now = NaiveDate::from_ymd_opt(2026, 11, 25).unwrap().and_hms_opt(22, 51, 0).unwrap();
    // CHEIP_FIRST: the phone as it starts the very first time (no saved data)
    let first = std::env::var("CHEIP_FIRST").is_ok();
    let store = if first { cheip_shell::store::Store::memory(cheip_shell::store::Data::first_start()) } else { cheip_shell::demo::store() };
    let st = controller::wire(&ui, store, now, false);

    if !first {
        cheip_shell::demo::apply(&ui, &st);
    }
    // CHEIP_REAL: only what works on the Lumia today (no Wi-Fi or modem icons)
    if std::env::var("CHEIP_REAL").is_ok() {
        let sys = ui.global::<cheip_shell::Sys>();
        sys.set_has_wifi(false);
        sys.set_has_cell(false);
        sys.set_wifi_on(false);
    }
    // CHEIP_ANIMCHECK: is anything forcing endless redraws on the idle home (lite, charging)?
    if std::env::var("CHEIP_ANIMCHECK").is_ok() {
        ui.global::<cheip_shell::Theme>().set_lite(true);
        let sys = ui.global::<cheip_shell::Sys>();
        sys.set_charging(true);
        sys.set_has_battery(true);
        sys.set_has_backlight(false);
        if let Ok(b) = std::env::var("CHEIP_BRIGHT") { sys.set_brightness(b.parse().unwrap_or(1.0)); }
        println!("ANIMCHECK brightness={}", sys.get_brightness());
        for _ in 0..3 { ctx.advance(1000); ctx.shot("animcheck"); }
        // One idle second at 60 Hz: how many frames does Slint want to repaint?
        let mut frames = 0;
        for _ in 0..60 {
            ctx.advance(16);
            let mut buf = vec![PremultipliedRgbaColor::default(); (w_px() * h_px()) as usize];
            if window.draw_if_needed(|r| { r.render(&mut buf, w_px() as usize); }) { frames += 1; }
        }
        println!("ANIMCHECK idle repaints per second={frames} active_animations={}", window.has_active_animations());
        // Cost of one full-screen frame (what every animation step pays on the phone)
        let mut buf = vec![PremultipliedRgbaColor::default(); (w_px() * h_px()) as usize];
        let t0 = std::time::Instant::now();
        let n: usize = std::env::var("CHEIP_FRAMES").ok().and_then(|v| v.parse().ok()).unwrap_or(200);
        for _ in 0..n {
            window.request_redraw();
            window.draw_if_needed(|r| { r.render(&mut buf, w_px() as usize); });
        }
        println!("ANIMCHECK full frame {:.1} ms on this PC", t0.elapsed().as_secs_f64() * 1000.0 / n as f64);
        return;
    }
    let shell = ui.global::<Shell>();
    let set = ui.global::<Settings>();
    let open = |id: &str| shell.invoke_open_app(id.into(), 152.0, 300.0, 56.0);

    // CHEIP_ONLY=settings: the Settings pages one by one (CHEIP_PAGES, comma separated)
    if std::env::var("CHEIP_ONLY").map(|v| v == "settings").unwrap_or(false) {
        ctx.advance(1500);
        shell.invoke_unlock();
        ctx.advance(800);
        // CHEIP_LANG=it: the pages in another language (longer words)
        if let Ok(l) = std::env::var("CHEIP_LANG") {
            cheip_shell::i18n::set(&l);
        }
        let t0 = std::time::Instant::now();
        open("settings");
        ctx.advance(16);
        println!("SETTINGS opened in {:.0} ms on this PC", t0.elapsed().as_secs_f64() * 1000.0);
        ctx.advance(700);
        ctx.shot("settings");
        // half way into a page: it slides over the list
        set.invoke_open_page("sound".into());
        ctx.advance(120);
        ctx.shot("settings-sliding");
        ctx.advance(600);
        for p in std::env::var("CHEIP_PAGES").unwrap_or_else(|_| "network,wifi,devices,apps,apps_all,notifications,battery,storage,sound,display,nightlight,style,a11y,security,lockscreen,location,android,system,gestures,keyboard,datetime,update,reset,developer,about".into()).split(',') {
            set.invoke_open_page(p.into());
            ctx.advance(500);
            ctx.shot(&format!("settings-{p}"));
        }
        // what took the battery and the data, with made-up numbers
        set.invoke_open_page("battery".into());
        ctx.advance(700);
        cheip_shell::ctl_battery::demo(&ui);
        ctx.advance(500);
        ctx.shot("settings-battery-use");
        set.invoke_open_page("datause".into());
        ctx.advance(700);
        ctx.shot("settings-datause-empty");
        cheip_shell::ctl_usage::demo(&ui, true);
        ctx.advance(500);
        ctx.shot("settings-datause");
        ctx.wheel(-2000.0);
        ctx.shot("settings-datause-end");
        ctx.wheel(2000.0);
        cheip_shell::ctl_usage::demo(&ui, false);
        ctx.advance(500);
        ctx.shot("settings-datause-totals");
        set.invoke_open_page("battery".into());
        ctx.advance(700);
        cheip_shell::ctl_battery::demo(&ui);
        ctx.wheel(-420.0);
        ctx.shot("settings-battery-use-list");
        ctx.wheel(-420.0);
        ctx.shot("settings-battery-use-more");
        ctx.wheel(-2000.0);
        ctx.shot("settings-battery-use-end");
        return;
    }

    // CHEIP_ONLY=tiles: the live tiles home, its looks, its edit mode and the
    // list of all apps; and that it draws nothing while nothing changes
    if std::env::var("CHEIP_ONLY").map(|v| v == "tiles").unwrap_or(false) {
        live_tiles(&ui, &mut ctx);
        return;
    }

    // CHEIP_ONLY=contacts: a contact with several numbers in the list, its
    // sheet, its form (with a number added) and the Messages picker
    if std::env::var("CHEIP_ONLY").map(|v| v == "contacts").unwrap_or(false) {
        let tap = |x: f32, y: f32| {
            let p = slint::LogicalPosition::new(x, y);
            window.dispatch_event(WindowEvent::PointerPressed { position: p, button: slint::platform::PointerEventButton::Left });
            window.dispatch_event(WindowEvent::PointerReleased { position: p, button: slint::platform::PointerEventButton::Left });
        };
        let (w, h) = (w_px() as f32 / 2.0, h_px() as f32 / 2.0);
        let land = w > h;
        ctx.advance(1500);
        shell.invoke_unlock();
        ctx.advance(800);
        // with a SIM in: signal and 4G at the right edge, beside the battery
        let sys = ui.global::<Sys>();
        sys.set_has_cell(true);
        sys.set_cell_tech("4G".into());
        sys.set_cell_bars(3);
        ctx.advance(300);
        ctx.shot("contacts-home-sim");
        open("phone");
        ctx.advance(900);
        ui.global::<Phone>().set_tab(2);
        ctx.advance(400);
        ctx.shot("contacts-list");
        // no contacts yet: the import button in the middle
        {
            let all = ui.global::<Phone>().get_contacts();
            ui.global::<Phone>().set_contacts(Default::default());
            ctx.advance(300);
            ctx.shot("contacts-empty");
            // a full address book, after a swipe: rows, headers, no holes
            let many: Vec<ContactRow> = (0..400)
                .map(|i| {
                    let l = char::from(b'A' + (i / 16) as u8).to_string();
                    let name = format!("{l}nna {i}");
                    let number = format!("+3933300{i:05}");
                    ContactRow { name: name.into(), number: number.into(), initial: l.clone().into(), section: if i % 16 == 0 { l.into() } else { "".into() }, first: i % 16 == 0, last: i % 16 == 15, ..Default::default() }
                })
                .collect();
            ui.global::<Phone>().set_contacts(slint::ModelRc::new(slint::VecModel::from(many)));
            ctx.advance(300);
            let b = slint::platform::PointerEventButton::Left;
            for _ in 0..3 {
                let at = |f: f32| slint::LogicalPosition::new(w / 2.0, h * f);
                window.dispatch_event(WindowEvent::PointerPressed { position: at(0.75), button: b });
                for k in 1..=8 {
                    window.dispatch_event(WindowEvent::PointerMoved { position: at(0.75 - 0.06 * k as f32) });
                    ctx.advance(16);
                }
                window.dispatch_event(WindowEvent::PointerReleased { position: at(0.27), button: b });
                ctx.advance(700);
            }
            ctx.shot("contacts-many");
            ui.global::<Phone>().set_contacts(all);
            ctx.advance(300);
            // back to the top of the list
            ui.global::<Phone>().set_tab(0);
            ctx.advance(300);
            ui.global::<Phone>().set_tab(2);
            ctx.advance(300);
        }
        // Marco, the favorite: the first row, with two numbers
        let (cx, top) = if land { (88.0, 72.0) } else { (0.0, 96.0) };
        tap(cx + (w - cx) / 2.0, top + 80.0);
        ctx.advance(800);
        ctx.shot("contacts-sheet");
        // Edit: the fourth of the sheet's actions
        let sheet_h = (380.0f32 + 2.0 * 64.0 + 8.0).min(h - 40.0);
        tap(12.0 + (w - 24.0) * 7.0 / 8.0, h - sheet_h + 194.0 + 24.0);
        ctx.advance(800);
        ctx.shot("contacts-edit");
        ui.global::<Phone>().invoke_form_add();
        ctx.advance(400);
        ctx.shot("contacts-edit-added");
        // the new row takes Luca's only number: Luca goes, and a toast says so
        let ph = ui.global::<Phone>();
        ph.invoke_form_set(2, "other".into(), "+39 347 556 7788".into());
        ph.invoke_save_contact("+39 333 123 4567".into(), "Marco".into());
        ctx.advance(600);
        ctx.shot("contacts-moved-toast");
        shell.invoke_close_app();
        ctx.advance(800);
        open("messages");
        ctx.advance(900);
        ui.global::<Msg>().invoke_pick_search("mar".into());
        tap(w - 60.0, h - 60.0);
        ctx.advance(800);
        ctx.shot("contacts-message-pick");
        return;
    }
    // CHEIP_ONLY=ps2: the library, a game's options, the settings, the files
    // and the menu over a game
    if std::env::var("CHEIP_ONLY").map(|v| v == "ps2").unwrap_or(false) {
        use cheip_shell::{ctl_ps2::demo, Ps2};
        ctx.advance(1500);
        shell.invoke_unlock();
        ctx.advance(800);
        let p = ui.global::<Ps2>();
        open("files");
        ctx.advance(1200);
        shell.set_app_id("linux.armsx2-cheip".into());
        ctx.advance(400);
        ctx.shot("ps2-empty");
        demo(&ui, "games");
        ctx.advance(300);
        ctx.shot("ps2-no-bios");
        demo(&ui, "bios");
        demo(&ui, "ring 1");
        ctx.advance(300);
        ctx.shot("ps2-library");
        demo(&ui, "ring 0");
        p.invoke_flip_list();
        ctx.advance(300);
        ctx.shot("ps2-list");
        p.invoke_flip_list();
        p.invoke_hold_game(1);
        ctx.advance(900);
        ctx.shot("ps2-game");
        p.invoke_close_sheet();
        ctx.advance(500);
        p.invoke_more();
        ctx.advance(900);
        ctx.shot("ps2-more");
        p.invoke_close_sheet();
        ctx.advance(500);
        for (group, name) in [(0, "general"), (1, "graphics"), (2, "speed"), (3, "sound"), (5, "controls"), (6, "fixes")] {
            demo(&ui, "page settings");
            demo(&ui, &format!("group {group}"));
            ctx.advance(400);
            ctx.shot(&format!("ps2-set-{name}"));
        }
        demo(&ui, "group 1");
        demo(&ui, "tap set:scale");
        ctx.advance(900);
        ctx.shot("ps2-choices");
        p.invoke_close_sheet();
        ctx.advance(500);
        p.set_searching(true);
        p.set_query("sharp".into());
        p.invoke_search("sharp".into());
        ctx.advance(600);
        ctx.shot("ps2-search");
        demo(&ui, "page game");
        ctx.advance(400);
        ctx.shot("ps2-own-settings");
        for page in ["manage", "bios", "states"] {
            demo(&ui, &format!("page {page}"));
            ctx.advance(400);
            ctx.shot(&format!("ps2-{page}"));
        }
        demo(&ui, "page library");
        shell.set_wl_app(true);
        shell.set_wl_full(true);
        shell.set_wl_has_frame(true);
        demo(&ui, "play");
        ctx.advance(400);
        p.invoke_open_menu();
        ctx.advance(900);
        ctx.shot("ps2-menu");
        for n in 1..=8 {
            demo(&ui, &format!("ring {}", n % 2));
            p.set_cur(4 + n);
            ctx.advance(60);
        }
        demo(&ui, "ring 1");
        p.set_cur(9);
        ctx.advance(300);
        ctx.shot("ps2-menu-saves");
        demo(&ui, "ring 0");
        p.invoke_pick_tab(1);
        ctx.advance(400);
        ctx.shot("ps2-menu-graphics");
        p.invoke_pick_tab(6);
        ctx.advance(400);
        ctx.shot("ps2-menu-fixes");
        p.invoke_pick_tab(0);
        demo(&ui, "tap ask:quit");
        ctx.advance(900);
        ctx.shot("ps2-quit");
        p.invoke_close_sheet();
        p.set_peek(true);
        ctx.advance(700);
        ctx.shot("ps2-peek");
        return;
    }

    // CHEIP_ONLY=photos: the days, the albums, a photo, the editor, with
    // painted landscapes
    if std::env::var("CHEIP_ONLY").map(|v| v == "photos").unwrap_or(false) {
        use cheip_shell::PhotosG;
        let paint = |path: String, n: u32, w: u32, h: u32| {
            let hue = [(90, 140, 220), (250, 150, 90), (120, 90, 170), (60, 170, 190), (240, 190, 110)][n as usize % 5];
            let (sx, sy) = ((w * (2 + n % 6)) as f32 / 9.0, h as f32 * 0.3);
            let img = image::RgbImage::from_fn(w, h, |x, y| {
                let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
                let hill = |k: f32, a: f32, b: f32| b + a * (fx * k + n as f32).sin();
                let mix = |c: (i32, i32, i32), f: f32| image::Rgb([(c.0 as f32 * f).min(255.0) as u8, (c.1 as f32 * f).min(255.0) as u8, (c.2 as f32 * f).min(255.0) as u8]);
                if fy > hill(9.0, 0.06, 0.8) { mix((40, 80, 50), 1.0) }
                else if fy > hill(5.0, 0.1, 0.62) { mix((70, 110, 90), 1.0) }
                else if (x as f32 - sx).hypot(y as f32 - sy) < w.min(h) as f32 * 0.1 { image::Rgb([255, 244, 200]) }
                else { mix(hue, 0.7 + fy * 0.6) }
            });
            let p = home.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            img.save(p).unwrap();
        };
        for i in 0..9 { let _ = std::fs::remove_file(home.join(format!("Pictures/IMG_2026112{}_{:02}.jpg", i % 5, i))); }
        for i in 0..46u32 {
            let (w, h) = if i % 3 == 0 { (480, 640) } else { (640, 480) };
            paint(format!("Pictures/IMG_202611{:02}_1{}{:02}00.jpg", 25 - i / 7, i % 7, i), i, w, h);
        }
        for i in 0..3 { paint(format!("Pictures/Screenshots/Screenshot_20261124_09{i}000.png"), i + 3, 360, 640); }
        for i in 0..4 { paint(format!("Downloads/postcard {i}.jpg"), i * 2, 640, 480); }
        paint("Pictures/IMG_20261125_224000.jpg".into(), 1, 2000, 1500);
        std::fs::create_dir_all(home.join("Videos")).unwrap();
        for (i, f) in ["Sunset test.mp4", "Life.mp4"].iter().enumerate() {
            let _ = std::fs::rename(home.join("Movies").join(f), home.join(format!("Videos/VID_20261125_20{i}000.mp4")));
        }
        // written two days before the day of these screens
        let day = std::time::UNIX_EPOCH + Duration::from_secs(NaiveDate::from_ymd_opt(2026, 11, 23).unwrap().and_hms_opt(12, 0, 0).unwrap().and_utc().timestamp() as u64);
        for d in ["Movies", "Downloads"] {
            for f in std::fs::read_dir(home.join(d)).unwrap().flatten() {
                std::fs::File::options().append(true).open(f.path()).unwrap().set_modified(day).unwrap();
            }
        }
        ctx.advance(1500);
        shell.invoke_unlock();
        ctx.advance(800);
        ctx.shot("photos-home");
        cheip_shell::ctl_files::index(&ui, &st, false);
        let g = ui.global::<PhotosG>();
        open("photos");
        ctx.advance(1200);
        // made when it is drawn, filled just after
        ctx.advance(300);
        ctx.advance(300);
        ctx.shot("photos-days");
        println!("PHOTOS {} in the list, {} cells", g.get_count(), g.get_cells().row_count());
        assert!(g.get_cells().row_count() < 200);
        let (w, h) = (w_px() as f32 / 2.0, h_px() as f32 / 2.0);
        let b = slint::platform::PointerEventButton::Left;
        let at = |x: f32, y: f32| slint::LogicalPosition::new(x, y);
        // a scroll with the finger
        window.dispatch_event(WindowEvent::PointerPressed { position: at(w / 2.0, h * 0.75), button: b });
        for k in 1..=10 {
            window.dispatch_event(WindowEvent::PointerMoved { position: at(w / 2.0, h * (0.75 - 0.05 * k as f32)) });
            ctx.advance(16);
        }
        window.dispatch_event(WindowEvent::PointerReleased { position: at(w / 2.0, h * 0.25), button: b });
        ctx.advance(1500);
        ctx.shot("photos-scrolled");
        g.invoke_set_tab(0);
        ctx.advance(300);
        g.invoke_hold(1);
        g.invoke_tap(4);
        ctx.advance(300);
        ctx.shot("photos-selected");
        g.invoke_share();
        ctx.advance(800);
        ctx.shot("photos-share");
        ui.global::<ShareG>().set_open(false);
        ctx.advance(500);
        g.set_asking(true);
        ctx.advance(300);
        ctx.shot("photos-delete");
        g.invoke_back();
        g.invoke_back();
        g.invoke_set_tab(1);
        ctx.advance(300);
        ctx.shot("photos-albums");
        g.invoke_open_album(0);
        ctx.advance(300);
        ctx.shot("photos-album");
        g.invoke_back();
        g.invoke_back();
        ctx.advance(300);
        g.invoke_tap(0);
        ctx.advance(300);
        ctx.shot("photos-view");
        // half way to the next one, then there
        window.dispatch_event(WindowEvent::PointerPressed { position: at(w * 0.8, h / 2.0), button: b });
        for k in 1..=8 {
            window.dispatch_event(WindowEvent::PointerMoved { position: at(w * (0.8 - 0.06 * k as f32), h / 2.0) });
            ctx.advance(16);
        }
        ctx.shot("photos-swipe");
        window.dispatch_event(WindowEvent::PointerReleased { position: at(w * 0.32, h / 2.0), button: b });
        ctx.advance(700);
        ctx.shot("photos-video");
        g.invoke_play();
        ctx.advance(300);
        ctx.shot("photos-playing");
        assert!(g.invoke_back() && ui.global::<Files>().get_viewer().is_empty() && g.get_viewing());
        g.invoke_step(-1);
        ctx.advance(300);
        g.invoke_info();
        ctx.advance(700);
        ctx.shot("photos-info");
        g.invoke_back();
        ctx.advance(500);
        // two taps: closer
        for _ in 0..2 {
            window.dispatch_event(WindowEvent::PointerPressed { position: at(w * 0.4, h * 0.45), button: b });
            window.dispatch_event(WindowEvent::PointerReleased { position: at(w * 0.4, h * 0.45), button: b });
            ctx.advance(48);
        }
        ctx.advance(500);
        ctx.shot("photos-zoom");
        g.invoke_edit();
        ctx.advance(400);
        ctx.shot("photos-edit");
        g.invoke_set_ratio(2);
        ctx.advance(400);
        ctx.shot("photos-edit-square");
        g.invoke_set_ratio(0);
        g.invoke_crop_down(1.0, 1.0, 0.1, 0.1);
        g.invoke_crop_move(0.9, 0.7);
        g.invoke_turn();
        ctx.advance(400);
        ctx.shot("photos-edit-turned");
        g.set_edit_tab(1);
        g.set_bright(0.65);
        g.set_sat(0.85);
        g.invoke_adjust();
        ctx.advance(400);
        ctx.shot("photos-edit-light");
        g.invoke_back();
        ctx.advance(300);
        ctx.shot("photos-edit-leave");
        g.invoke_back();
        g.invoke_save_edit();
        ctx.advance(600);
        ctx.shot("photos-saved");
        assert!(home.join("Pictures/IMG_20261125_224000_edited.jpg").exists());
        return;
    }

    // CHEIP_ONLY=gamepad: the touch controller over a full-screen game, at
    // rest and with a stick, a button and the D-pad held
    if std::env::var("CHEIP_ONLY").map(|v| v == "gamepad").unwrap_or(false) {
        ctx.advance(1500);
        shell.invoke_unlock();
        ctx.advance(800);
        open("files");
        ctx.advance(1200);
        shell.set_wl_app(true);
        shell.set_wl_full(true);
        shell.set_wl_has_frame(true);
        shell.set_pad_able(true);
        ctx.advance(400);
        ctx.shot("gamepad-off");
        shell.set_pad_on(true);
        ctx.advance(400);
        ctx.shot("gamepad");
        let sz = ui.window().size().to_logical(ui.window().scale_factor());
        let v = cheip_shell::gamepad::layout(sz.width, sz.height);
        for (slot, n) in [(0, 9), (1, 7), (2, 4)] {
            let i = &v[n];
            cheip_shell::gamepad::touch(0, slot, i.x + i.w * 0.8, i.y + i.h / 2.0);
        }
        ctx.advance(200);
        ctx.shot("gamepad-held");
        return;
    }

    // CHEIP_ONLY=detoxpick: the Detox app list dragged to its end
    if std::env::var("CHEIP_ONLY").map(|v| v == "detoxpick").unwrap_or(false) {
        use slint::platform::{PointerEventButton, WindowEvent};
        ctx.advance(1500);
        shell.invoke_unlock();
        ctx.advance(800);
        open("detox");
        ctx.advance(1200);
        let d = ui.global::<cheip_shell::DetoxG>();
        d.set_picking(true);
        ctx.advance(900);
        ctx.shot("detoxpick-top");
        let sz = ui.window().size().to_logical(ui.window().scale_factor());
        let (x, y0) = (sz.width / 2.0, sz.height * 0.62);
        for n in 0..8 {
            ui.window().dispatch_event(WindowEvent::PointerPressed { position: slint::LogicalPosition::new(x, y0), button: PointerEventButton::Left });
            for k in 1..=10 {
                ctx.advance(16);
                ui.window().dispatch_event(WindowEvent::PointerMoved { position: slint::LogicalPosition::new(x, y0 - k as f32 * 16.0) });
            }
            ctx.advance(16);
            ui.window().dispatch_event(WindowEvent::PointerReleased { position: slint::LogicalPosition::new(x, y0 - 160.0), button: PointerEventButton::Left });
            ctx.advance(900);
            if n == 1 { ctx.shot("detoxpick-mid"); }
        }
        ctx.advance(1500);
        ctx.shot("detoxpick-end");
        return;
    }
    // CHEIP_ONLY=share: the share menu over the browser
    if std::env::var("CHEIP_ONLY").map(|v| v == "share").unwrap_or(false) {
        ctx.advance(1500);
        shell.invoke_unlock();
        ctx.advance(800);
        ui.global::<cheip_shell::ShareG>().invoke_share("Cheip OS".into(), "https://github.com/cheipstudio-cmyk/cheip-os".into());
        ctx.advance(800);
        ctx.shot("share");
        return;
    }
    // CHEIP_ONLY=browser: the browser's own bars over the sample page
    if std::env::var("CHEIP_ONLY").map(|v| v == "browser").unwrap_or(false) {
        ctx.advance(1500);
        shell.invoke_unlock();
        ctx.advance(800);
        let t = |title: &str, host: &str| cheip_shell::WebTab { title: title.into(), url: format!("https://{host}/").into(), host: host.into() };
        let w = ui.global::<cheip_shell::WebG>();
        w.set_tabs(slint::ModelRc::new(slint::VecModel::from(vec![t("Cheip OS", "cheipos.org"), t("Wikipedia, the free encyclopedia", "en.wikipedia.org"), t("DuckDuckGo", "duckduckgo.com")])));
        w.set_cur(0);
        w.set_url("https://cheipos.org/".into());
        w.set_host("cheipos.org".into());
        w.set_title("Cheip OS".into());
        open("browser");
        ctx.advance(1200);
        ctx.shot("browser-bars");
        return;
    }
    // CHEIP_ONLY=calendar: calendars added by their link, a linked event,
    // the Other calendars sheet and the question for an .ics file
    if std::env::var("CHEIP_ONLY").map(|v| v == "calendar").unwrap_or(false) {
        let tap = |x: f32, y: f32| {
            let p = slint::LogicalPosition::new(x, y);
            window.dispatch_event(WindowEvent::PointerPressed { position: p, button: slint::platform::PointerEventButton::Left });
            window.dispatch_event(WindowEvent::PointerReleased { position: p, button: slint::platform::PointerEventButton::Left });
        };
        ctx.advance(1500);
        shell.invoke_unlock();
        ctx.advance(800);
        {
            let ics = concat!(
                "BEGIN:VCALENDAR\r\nX-WR-CALNAME:Public holidays\r\n",
                "BEGIN:VEVENT\r\nUID:h1\r\nDTSTART;VALUE=DATE:20261225\r\nDTEND;VALUE=DATE:20261226\r\nSUMMARY:Christmas Day\r\nEND:VEVENT\r\n",
                "BEGIN:VEVENT\r\nUID:h2\r\nDTSTART;VALUE=DATE:20261226\r\nDTEND;VALUE=DATE:20261227\r\nSUMMARY:Boxing Day\r\nEND:VEVENT\r\n",
                "BEGIN:VEVENT\r\nUID:h3\r\nDTSTART;VALUE=DATE:20270101\r\nDTEND;VALUE=DATE:20270102\r\nSUMMARY:New Year's Day\r\nEND:VEVENT\r\n",
                "END:VCALENDAR\r\n"
            );
            let games = concat!(
                "BEGIN:VCALENDAR\r\n",
                "BEGIN:VEVENT\r\nUID:g1\r\nDTSTART;TZID=Europe/Rome:20261125T200000\r\nDTEND;TZID=Europe/Rome:20261125T214500\r\nRRULE:FREQ=WEEKLY;COUNT=6\r\nSUMMARY:Lions v Eagles\r\nLOCATION:Riverside Ground\r\nEND:VEVENT\r\n",
                "END:VCALENDAR\r\n"
            );
            let (from, to) = (NaiveDate::from_ymd_opt(2026, 9, 1).unwrap(), NaiveDate::from_ymd_opt(2027, 12, 31).unwrap());
            let mut s = st.borrow_mut();
            let t = now.and_utc().timestamp() - 600;
            for (name, host, text, error) in [("Public holidays", "calendar.google.com", ics, ""), ("Lions fixtures", "fixtures.example.org", games, ""), ("Team rota", "cloud.example.org", "", "Could not reach the site")] {
                let id = s.store.add_link(name, host);
                s.store.set_link_events(&id, &cheip_shell::ics::parse(text, from, to).events);
                if let Some(l) = s.store.data.cal_links.iter_mut().find(|l| l.id == id) {
                    l.updated = if error.is_empty() { t } else { 0 };
                    l.error = error.into();
                }
            }
        }
        open("calendar");
        ui.global::<Cal>().invoke_today();
        ctx.advance(1200);
        ctx.shot("calendar-linked");
        // the linked match, read only: the card after Groceries
        let n = 2usize;
        let sz = ui.window().size().to_logical(ui.window().scale_factor());
        if sz.width > sz.height {
            tap(sz.width * 0.55 + 100.0, 76.0 + 50.0 + 36.0 + (n.saturating_sub(1)) as f32 * 80.0);
        } else {
            let rows = ui.global::<Cal>().get_cells().iter().map(|c| c.row).max().unwrap_or(4) + 1;
            tap(180.0, 124.0 + rows as f32 * 46.0 + 10.0 + 50.0 + 36.0 + (n.saturating_sub(1)) as f32 * 80.0);
        }
        ctx.advance(700);
        ctx.shot("calendar-linked-event");
        tap(sz.width / 2.0, 30.0);
        ctx.advance(600);
        ui.global::<Cal>().invoke_next_month();
        ui.global::<Cal>().invoke_select(25);
        ctx.advance(600);
        ctx.shot("calendar-holiday");
        ui.global::<Cal>().invoke_open_links();
        ctx.advance(800);
        ctx.shot("calendar-other-calendars");
        ui.global::<Cal>().set_links_open(false);
        ctx.advance(600);
        let c = ui.global::<Cal>();
        c.set_import_name("Conference 2027.ics".into());
        c.set_import_count(6);
        c.set_import_text("Registration  ·  Tue 9 Feb, 08:30\nOpening talk  ·  Tue 9 Feb, 10:00\nWorkshops  ·  Tue 9 Feb, 14:00\nDinner  ·  Tue 9 Feb, 19:30\nand 2 more".into());
        c.set_import_open(true);
        ctx.advance(800);
        ctx.shot("calendar-import");
        return;
    }
    // CHEIP_ONLY=camera: the camera with a sample picture, three lenses
    if std::env::var("CHEIP_ONLY").map(|v| v == "camera").unwrap_or(false) {
        ctx.advance(1500);
        shell.invoke_unlock();
        ctx.advance(800);
        let c = ui.global::<cheip_shell::Cam>();
        let (w, h) = (300u32, 400u32);
        let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(w, h);
        for (i, px) in buf.make_mut_slice().iter_mut().enumerate() {
            let (x, y) = ((i as u32 % w) as f32 / w as f32, (i as u32 / w) as f32 / h as f32);
            *px = slint::Rgba8Pixel { r: (40.0 + 120.0 * y) as u8, g: (90.0 + 90.0 * (1.0 - y) + 30.0 * x) as u8, b: (150.0 - 60.0 * y) as u8, a: 255 };
        }
        c.set_frame(slint::Image::from_rgba8(buf.clone()));
        c.set_last(slint::Image::from_rgba8(buf));
        c.set_has_last(true);
        c.set_available(true);
        c.set_live(true);
        c.set_message("".into());
        c.set_has_flash(true);
        c.set_can_flip(true);
        c.set_lenses(slint::ModelRc::new(slint::VecModel::from(vec!["0.5×".into(), "1×".into(), "2×".into()])));
        c.set_lens_cur(1);
        open("camera");
        ctx.advance(1200);
        ctx.shot("camera-photo");
        c.set_level(true);
        c.set_roll(4.0);
        c.set_roll_ok(true);
        ctx.advance(500);
        ctx.shot("camera-level");
        c.set_level(false);
        c.set_aspect(1);
        c.set_grid(true);
        c.set_timer(3);
        c.set_counting(2);
        ctx.advance(600);
        ctx.shot("camera-wide-timer");
        c.set_counting(0);
        c.set_mode(1);
        c.set_recording(true);
        c.set_rec_time("0:12".into());
        ctx.advance(600);
        ctx.shot("camera-recording");
        return;
    }
    // CHEIP_ONLY=novagram: the Telegram client with sample chats
    if std::env::var("CHEIP_ONLY").map(|v| v == "novagram").unwrap_or(false) {
        ctx.advance(1500);
        shell.invoke_unlock();
        ctx.advance(800);
        if let Ok(mut on) = cheip_shell::controller::OPTIONAL_ON.lock() {
            on.push("novagram".into());
        }
        open("novagram");
        ctx.advance(900);
        ctx.shot("novagram-login");
        cheip_shell::ctl_novagram::preview(&ui);
        ctx.advance(900);
        ctx.shot("novagram");
        ui.global::<cheip_shell::Nova>().set_chatting(true);
        std::env::set_var("NOVA_DEMO", "chat");
        cheip_shell::ctl_novagram::preview(&ui);
        ctx.advance(900);
        ctx.shot("novagram-chat");
        {
            let n = ui.global::<cheip_shell::Nova>();
            n.set_call_who("Tom".into());
            n.set_call_initial("T".into());
            n.set_call_hue(3);
            n.set_call_incoming(true);
            n.set_call_state(0);
            n.set_call_on(true);
        }
        ctx.advance(600);
        ctx.shot("novagram-call-in");
        {
            let n = ui.global::<cheip_shell::Nova>();
            n.set_call_state(4);
            n.set_call_time("2:41".into());
        }
        ctx.advance(600);
        ctx.shot("novagram-call");
        ui.global::<cheip_shell::Nova>().set_call_on(false);
        return;
    }
    // CHEIP_ONLY=code: the editor on a small project, the files, the
    // problems, the assistant and the terminal
    if std::env::var("CHEIP_ONLY").map(|v| v == "code").unwrap_or(false) {
        ctx.advance(1500);
        shell.invoke_unlock();
        ctx.advance(800);
        if let Ok(mut on) = cheip_shell::controller::OPTIONAL_ON.lock() {
            on.push("code".into());
        }
        open("code");
        ctx.advance(900);
        for m in ["", "files", "problems", "ai", "term"] {
            cheip_shell::ctl_code::preview(&ui, m);
            ctx.advance(900);
            ctx.shot(if m.is_empty() { "code".to_string() } else { format!("code-{m}") }.as_str());
        }
        return;
    }
    // CHEIP_ONLY=pipe: the videos, a search, a video with its page
    if std::env::var("CHEIP_ONLY").map(|v| v == "pipe").unwrap_or(false) {
        ctx.advance(1500);
        shell.invoke_unlock();
        ctx.advance(800);
        if let Ok(mut on) = cheip_shell::controller::OPTIONAL_ON.lock() {
            on.push("pipe".into());
        }
        cheip_shell::ctl_pipe::preview(&ui, "");
        open("pipe");
        ctx.advance(900);
        for m in ["", "channels", "library", "search", "settings", "video", "comments", "menu", "full"] {
            cheip_shell::ctl_pipe::preview(&ui, m);
            ctx.advance(900);
            ctx.shot(if m.is_empty() { "pipe".to_string() } else { format!("pipe-{m}") }.as_str());
        }
        return;
    }
    // CHEIP_ONLY=remote: the TV remote (phones with an infrared blaster):
    // the keys, the brand list and the guided "Find my TV"
    if std::env::var("CHEIP_ONLY").map(|v| v == "remote").unwrap_or(false) {
        ctx.advance(1500);
        shell.invoke_unlock();
        ctx.advance(800);
        if let Ok(mut on) = cheip_shell::controller::OPTIONAL_ON.lock() {
            on.push("remote".into());
        }
        let r = ui.global::<cheip_shell::Remote>();
        let brands: Vec<slint::SharedString> = ["Samsung", "LG", "Sony", "Philips", "Panasonic", "TCL", "Hisense", "Sharp", "Toshiba", "Grundig"].iter().map(|b| (*b).into()).collect();
        r.set_brands(slint::ModelRc::new(slint::VecModel::from(brands)));
        r.set_brand(0);
        r.set_brand_name("Samsung".into());
        open("remote");
        ctx.advance(1200);
        ctx.shot("remote");
        r.set_picking(true);
        ctx.advance(800);
        ctx.shot("remote-brands");
        r.set_picking(false);
        r.set_finding(true);
        r.set_find_phase(0);
        ctx.advance(800);
        ctx.shot("remote-find-brand");
        r.set_find_phase(1);
        r.set_find_step(0);
        r.set_find_index(3);
        r.set_find_total(42);
        ctx.advance(800);
        ctx.shot("remote-find-power");
        r.set_find_step(1);
        r.set_find_worked("Power".into());
        ctx.advance(800);
        ctx.shot("remote-find-volume");
        r.set_find_phase(2);
        r.set_find_worked("Power, Volume +, Volume -, Mute".into());
        ctx.advance(800);
        ctx.shot("remote-find-name");
        return;
    }
    // CHEIP_ONLY=maps: the map, a search, a way and the guidance (tiles
    // from the network when there is one, the plain ground otherwise)
    if std::env::var("CHEIP_ONLY").map(|v| v == "maps").unwrap_or(false) {
        ctx.advance(1500);
        shell.invoke_unlock();
        ctx.advance(800);
        if let Ok(mut on) = cheip_shell::controller::OPTIONAL_ON.lock() {
            on.push("maps".into());
        }
        // tiles kept from the network beforehand (CHEIP_MAP_CACHE=folder), so
        // the pictures show a real map without going online
        if let (Ok(src), Ok(home)) = (std::env::var("CHEIP_MAP_CACHE"), std::env::var("HOME")) {
            let dst = std::path::Path::new(&home).join(".cache");
            let _ = std::fs::create_dir_all(&dst);
            let _ = std::process::Command::new("cp").arg("-r").arg(&src).arg(&dst).status();
        }
        open("maps");
        ctx.advance(3000);
        cheip_shell::ctl_maps::preview(&ui, "");
        ctx.advance(6000);
        ctx.shot("maps");
        for m in ["search", "route", "nav"] {
            cheip_shell::ctl_maps::preview(&ui, m);
            ctx.advance(4000);
            ctx.shot(&format!("maps-{m}"));
        }
        return;
    }
    // CHEIP_ONLY=mail: just the Mail app (setup, list, folders, reading, writing)
    if std::env::var("CHEIP_ONLY").map(|v| v == "mail").unwrap_or(false) {
        ctx.advance(1500);
        shell.invoke_unlock();
        ctx.advance(800);
        open("mail");
        ctx.advance(900);
        ui.global::<cheip_shell::MailG>().invoke_email_typed("eugenio@gmail.com".into());
        ctx.advance(300);
        ctx.shot("mail-setup");
        cheip_shell::ctl_mail::preview(&ui);
        ctx.advance(900);
        ctx.shot("mail");
        ui.global::<cheip_shell::MailG>().set_drawer(true);
        ctx.advance(700);
        ctx.shot("mail-folders");
        ui.global::<cheip_shell::MailG>().set_drawer(false);
        ctx.advance(500);
        cheip_shell::ctl_mail::preview_read(&ui);
        ctx.advance(160);
        ctx.shot("mail-opening");
        ctx.advance(700);
        ctx.shot("mail-read");
        ui.global::<cheip_shell::MailG>().invoke_compose();
        ctx.advance(160);
        ctx.shot("mail-compose-in");
        ctx.advance(700);
        ctx.shot("mail-compose");
        let g = ui.global::<cheip_shell::MailG>();
        g.set_composing(false);
        g.set_reading(false);
        ctx.advance(500);
        g.set_moving(true);
        g.set_drawer(true);
        ctx.advance(700);
        ctx.shot("mail-move");
        g.set_drawer(false);
        g.set_moving(false);
        g.set_searching(true);
        ctx.advance(600);
        ctx.shot("mail-search");
        return;
    }
    // CHEIP_FIRST: first start home, its edit state, the big clock's
    // Customize sheet, the widget picker, small widgets with the big one,
    // a widget held and dragged, and the calendar's new event sheet
    if first {
        let press = |x: f32, y: f32| window.dispatch_event(WindowEvent::PointerPressed { position: slint::LogicalPosition::new(x, y), button: slint::platform::PointerEventButton::Left });
        let mv = |x: f32, y: f32| window.dispatch_event(WindowEvent::PointerMoved { position: slint::LogicalPosition::new(x, y) });
        let release = |x: f32, y: f32| window.dispatch_event(WindowEvent::PointerReleased { position: slint::LogicalPosition::new(x, y), button: slint::platform::PointerEventButton::Left });
        let sys = ui.global::<cheip_shell::Sys>();
        ui.global::<Weather>().set_temp("8°".into());
        ui.global::<Weather>().set_place("Sesto Calende".into());
        ui.global::<Weather>().set_desc("Mostly sunny".into());
        shell.invoke_unlock();
        ctx.advance(1500);
        ctx.shot("first-home");
        // hold the big clock: edit mode with its remove and edit buttons
        // the middle of the big clock, whatever the screen size
        let (hx, hy) = (w_px() as f32 / 4.0, 48.0 + (h_px() as f32 / 2.0 - 160.0) * 0.3);
        press(hx, hy);
        ctx.advance(600);
        release(hx, hy);
        ctx.advance(700);
        ctx.shot("first-hold-hero");
        sys.set_hero_sheet(true);
        ctx.advance(700);
        ctx.shot("hero-customize");
        sys.set_hero_alpha(0.15);
        sys.set_hero_tone(2);
        ctx.advance(500);
        ctx.shot("hero-customize-glass");
        sys.set_hero_alpha(0.94);
        sys.set_hero_tone(0);
        sys.set_hero_sheet(false);
        ctx.advance(600);
        shell.set_widget_picker(true);
        ctx.advance(800);
        ctx.shot("widget-picker");
        press(180.0, 560.0);
        for k in 1..=12 { ctx.advance(16); mv(180.0, 560.0 - k as f32 * 30.0); }
        release(180.0, 200.0);
        ctx.advance(1200);
        ctx.shot("widget-picker-scrolled");
        // drag the sheet down by its header: it follows the finger
        press(180.0, 100.0);
        for k in 1..=6 { ctx.advance(16); mv(180.0, 100.0 + k as f32 * 20.0); }
        ctx.advance(16);
        ctx.shot("widget-picker-dragging");
        release(180.0, 220.0);
        ctx.advance(800);
        shell.set_widget_picker(false);
        shell.invoke_widget_add("weather".into());
        shell.invoke_widget_add("bat".into());
        shell.set_edit_mode(false);
        ctx.advance(900);
        ctx.shot("home-hero-and-widgets");
        // hold the second small widget and drag it onto the first
        let (sw, sh) = (w_px() as f32 / 2.0, h_px() as f32 / 2.0);
        let wy = 48.0 + 2.0 * ((sh - 108.0 - 48.0 - 8.0) / 4.0) + 50.0;
        let _ = sw;
        press(270.0 * sw / 360.0, wy);
        ctx.advance(600);
        for k in 1..=8 { ctx.advance(16); mv(270.0 - k as f32 * 20.0, wy + 4.0); }
        ctx.advance(200);
        ctx.shot("widget-drag");
        release(110.0, wy + 4.0);
        ctx.advance(800);
        shell.set_edit_mode(false);
        ctx.advance(500);
        // edit mode with 4, 3 and 2 columns: no badge or label over another
        sys.invoke_hero_set(false);
        for c in [4, 3, 2] {
            ui.global::<Style>().set_grid_cols(c);
            shell.set_edit_mode(true);
            ctx.advance(900);
            ctx.shot(&format!("edit-cols-{c}"));
        }
        ui.global::<Style>().set_grid_cols(4);
        sys.invoke_hero_set(true);
        shell.set_edit_mode(false);
        ctx.advance(600);
        open("calendar");
        ctx.advance(900);
        let (w, h) = (w_px() as f32 / 2.0, h_px() as f32 / 2.0);
        press(w - 56.0, h - 56.0);
        release(w - 56.0, h - 56.0);
        release(304.0, 584.0);
        ctx.advance(700);
        ctx.shot("calendar-new-event");
        return;
    }

    // CHEIP_DETOX: the Detox app, every clock style on the Detox home, night
    // CHEIP_SIM: the SIM PIN screen, then the PUK one
    if std::env::var("CHEIP_SIM").is_ok() {
        shell.invoke_unlock();
        ctx.advance(600);
        let g = ui.global::<cheip_shell::SimG>();
        g.set_retries(3);
        g.set_shown(true);
        ctx.advance(600);
        ctx.shot("sim-pin");
        g.set_wrong(true);
        g.set_retries(2);
        ctx.advance(300);
        ctx.shot("sim-wrong");
        g.set_wrong(false);
        g.set_puk(true);
        g.set_retries(10);
        ctx.advance(300);
        ctx.shot("sim-puk");
        return;
    }
    if std::env::var("CHEIP_DETOX").is_ok() {
        shell.invoke_unlock();
        ctx.advance(1200);
        let d = ui.global::<DetoxG>();
        let it = |id: &str, name: &str, g: slint::SharedString, on: bool| DetoxItem { id: id.into(), name: name.into(), glyph: g, on };
        let ic = ui.global::<Icons>();
        let all = vec![
            it("phone", "Phone", ic.get_phone_f(), true),
            it("messages", "Messages", ic.get_message_f(), true),
            it("camera", "Camera", ic.get_camera_f(), false),
            it("org.videolan.vlc", "VLC", ic.get_music_f(), true),
            it("notes", "Notes", ic.get_notes_f(), false),
            it("browser", "Browser", ic.get_globe_f(), false),
        ];
        let fixed: Vec<DetoxItem> = all[..2].to_vec();
        let all: Vec<DetoxItem> = all[2..].to_vec();
        let chosen: Vec<DetoxItem> = all.iter().filter(|a| a.on).cloned().collect();
        d.set_fixed(slint::ModelRc::new(slint::VecModel::from(fixed)));
        d.set_apps(slint::ModelRc::new(slint::VecModel::from(all)));
        d.set_chosen(slint::ModelRc::new(slint::VecModel::from(chosen)));
        d.set_words_a("twenty five past".into());
        d.set_words_b("ten".into());
        d.set_since("Detox for 1 h 20 min".into());
        d.set_style(0);
        open("detox");
        ctx.advance(1200);
        ctx.shot("detox-app");
        d.set_picking(true);
        ctx.advance(700);
        ctx.shot("detox-pick");
        d.set_picking(false);
        ctx.advance(500);
        shell.invoke_close_app();
        ctx.advance(900);
        d.set_active(true);
        d.set_intro(true);
        ctx.advance(16);
        ctx.shot("detox-intro-start");
        ctx.advance(450);
        ctx.shot("detox-intro");
        ctx.advance(500);
        ctx.shot("detox-intro-late");
        ctx.advance(2000);
        for i in 0..12 {
            d.set_style(i);
            d.set_color(if i >= 8 { (i - 6) as i32 } else { 0 });
            ctx.advance(500);
            ctx.shot(&format!("detox-home-{i}"));
        }
        ctx.shot("detox-home-nohint");
        d.set_style(8);
        d.set_color(5);
        d.set_night(true);
        d.set_drift_x(0.2);
        d.set_drift_y(0.65);
        ctx.advance(5000);
        ctx.shot("detox-night");
        d.set_landscape(true);
        d.set_style(0);
        ctx.advance(5000);
        ctx.shot("detox-bedside");
        return;
    }
    // CHEIP_PREVIEW: the screens added lately (Store, new contact with country
    // code, new message with contacts, keyboard edit bar)
    if std::env::var("CHEIP_PREVIEW").is_ok() {
        let tap = |x: f32, y: f32| {
            let p = slint::LogicalPosition::new(x, y);
            window.dispatch_event(WindowEvent::PointerPressed { position: p, button: slint::platform::PointerEventButton::Left });
            window.dispatch_event(WindowEvent::PointerReleased { position: p, button: slint::platform::PointerEventButton::Left });
        };
        ui.global::<Style>().invoke_set_wallpaper(1);
        ctx.advance(500);
        ui.global::<Sys>().set_w_show(true);
        ui.global::<Sys>().set_w_ram(true);
        ui.global::<Sys>().set_w_bat(true);
        shell.invoke_widget_add("weather".into());
        shell.invoke_widget_add("music".into());
        ui.global::<Weather>().set_temp("8°".into());
        ui.global::<Weather>().set_place("Sesto Calende".into());
        ui.global::<Weather>().set_desc("Mostly sunny".into());
        ui.global::<Style>().set_labels(false);
        // lock screen: notification icons, one opened, the player
        {
            let au = ui.global::<cheip_shell::Audio>();
            au.set_active(true); au.set_playing(true); au.set_title("Midnight Synthwave".into()); au.set_sub("Kiasmos · Aether Sessions".into()); au.set_progress(0.62);
        }
        ctx.advance(600);
        ctx.shot("lock-icons");
        tap(156.0, 640.0 - 172.0);
        ctx.advance(500);
        ctx.shot("lock-peek");
        ui.global::<Sys>().set_lock_type(1);
        tap(180.0, 640.0 - 96.0);
        ctx.advance(500);
        ctx.shot("lock-pin");
        ui.global::<Sys>().set_lock_type(2);
        ctx.advance(400);
        ctx.shot("lock-pattern");
        ui.global::<Sys>().set_lock_type(0);
        tap(180.0, 640.0 - 110.0 + 24.0); // Cancel closes the pad
        ctx.advance(400);
        shell.set_controls_open(true);
        ctx.advance(700);
        ctx.shot("shade-player");
        shell.set_controls_open(false);
        ctx.advance(500);
        shell.invoke_unlock();
        ctx.advance(1500);
        ctx.shot("home-widgets");
        open("messages");
        ctx.advance(900);
        shell.invoke_close_app();
        ctx.advance(1500);
        ctx.shot("home-running");
        ui.global::<Style>().set_labels(true);
        ctx.advance(600);
        ctx.shot("home-labels");
        shell.set_edit_mode(true);
        ctx.advance(900);
        ctx.shot("home-edit");
        shell.set_widget_picker(true);
        ctx.advance(900);
        ctx.shot("home-widget-picker");
        shell.set_widget_picker(false);
        shell.set_edit_mode(false);
        ctx.advance(600);
        {
            use slint::Model;
            let ids: Vec<String> = shell.get_dock().iter().map(|a| a.id.to_string()).collect();
            let n = ids.len();
            for (k, id) in ids.iter().enumerate() {
                shell.invoke_unpin(id.into());
                ctx.advance(900);
                ctx.shot(&format!("home-dock-{}", n - k - 1));
            }
            for id in ids.iter() {
                shell.invoke_pin(id.into());
            }
            ctx.advance(600);
        }
        ctx.advance(600);
        open("settings");
        ctx.advance(900);
        set.invoke_open_page("lockscreen".into());
        ctx.advance(700);
        ctx.shot("settings-lockscreen");
        set.set_lock_setup(1);
        set.set_lock_setup_open(true);
        ctx.advance(600);
        ctx.shot("settings-lock-setpin");
        set.set_lock_setup_open(false);
        ctx.advance(300);
        set.invoke_open_page("network".into());
        ctx.advance(700);
        ctx.shot("settings-network");
        set.invoke_open_page("hotspot".into());
        ctx.advance(700);
        ctx.shot("settings-hotspot");
        set.invoke_open_page("keyboard".into());
        ctx.advance(700);
        ctx.shot("settings-keyboard");
        ui.global::<cheip_shell::Kbd>().set_size(140);
        shell.set_wl_app(true);
        shell.set_wl_kb(true);
        ctx.advance(900);
        ctx.shot("settings-keyboard-tall");
        shell.set_wl_kb(false);
        shell.set_wl_app(false);
        ui.global::<cheip_shell::Kbd>().set_size(100);
        ui.global::<Sys>().set_resolution(1);
        set.invoke_open_page("display".into());
        ctx.advance(700);
        ctx.shot("settings-display");
        {
            let y = ui.global::<Sys>();
            y.set_battery(64); y.set_has_battery(true); y.set_charging(false); y.set_eco_on(true);
            y.set_bat_time("About 9 h 40 min left".into());
            y.set_bat_current("Using 182 mA".into());
            y.set_bat_health("Not reported by this battery".into());
            y.set_bat_cycles("3.4 since Cheip OS was installed".into());
            y.set_saver_auto(15); y.set_low_warn(15);
            y.set_cpu_clock("787 MHz now, top 787 MHz".into());
            y.set_gpu_clock("200 MHz now, top 320 MHz".into());
            y.set_cores("2 of 4 on".into());
            y.set_mem_used(352); y.set_mem_total(737); y.set_swap_used(146); y.set_swap_total(1105);
        }
        set.invoke_open_page("nightlight".into());
        ctx.advance(300);
        set.invoke_row_toggled("p:nightlight".into(), true);
        ctx.advance(600);
        eprintln!("night-alpha after switch: {}", ui.global::<Sys>().get_night_alpha());
        ctx.shot("settings-nightlight-on");
        ui.global::<Shell>().set_controls_open(true);
        ctx.advance(600);
        ui.global::<Sys>().set_qs_edit(true);
        ctx.advance(400);
        ctx.shot("qs-edit");
        ui.global::<Sys>().invoke_qs_remove("torcia".into());
        ctx.advance(400);
        ctx.shot("qs-edit-removed");
        ui.global::<Sys>().invoke_qs_reset();
        ui.global::<Sys>().set_qs_edit(false);
        ui.global::<Shell>().set_controls_open(false);
        ctx.advance(600);
        set.invoke_row_toggled("p:nightlight".into(), false);
        ctx.advance(300);
        set.invoke_open_page("lockscreen".into());
        ctx.advance(300);
        set.invoke_row_clicked("opt:lock_left".into());
        ctx.advance(500);
        ctx.shot("settings-choice-sheet");
        set.set_choice_open(false);
        ctx.advance(400);
        set.invoke_open_page("battery".into());
        ctx.advance(700);
        ctx.shot("settings-battery");
        set.invoke_open_page("system".into());
        ctx.advance(700);
        ctx.shot("settings-system");
        ui.global::<Sys>().set_mem_used(352);
        set.invoke_open_page("style".into());
        ctx.advance(700);
        ctx.shot("settings-style");
        ui.global::<cheip_shell::Style>().invoke_set_pure_black(true);
        ctx.advance(500);
        ctx.shot("settings-style-black");
        ui.global::<cheip_shell::Style>().invoke_set_pure_black(false);
        ctx.advance(500);
        ui.global::<Sys>().set_android_ready(false);
        ui.global::<Sys>().set_android_state("Not set up yet. Set up downloads Android for the apps, about 600 MB over Wi-Fi".into());
        set.invoke_open_page("android".into());
        ctx.advance(700);
        ctx.shot("settings-android");
        ui.global::<Sys>().set_android_state("Downloading Android: 212 of 598 MB".into());
        ui.global::<Sys>().set_android_phase("download".into());
        ui.global::<Sys>().set_android_progress(212.0 / 598.0);
        ctx.advance(300);
        ctx.shot("settings-android-download");
        shell.invoke_close_app();
        ctx.advance(800);
        cheip_shell::ctl_store::push(&ui);
        let g = ui.global::<StoreG>();
        let mk = |id: &str, name: &str, sum: &str, action: &str, busy: bool, p: f32| StoreItem {
            id: id.into(), glyph: "".into(), name: name.into(), summary: sum.into(),
            category: (match id { "com.aurora.store" => "Stores", "org.schabi.newpipe" | "org.videolan.vlc" => "Video", "app.organicmaps" => "Maps", "org.telegram.messenger" => "Chat", _ => "Podcasts" }).into(),
            version: "".into(), size: "18 MB".into(),
            icon: slint::Image::default(), has_icon: false, action: action.into(), busy, progress: p, fixed: false, big: false,
        };
        g.set_apps(slint::ModelRc::new(slint::VecModel::from(vec![
            mk("com.aurora.store", "Aurora Store", "Apps from Google Play, without a Google account", "Install", false, 0.0),
            mk("org.schabi.newpipe", "NewPipe", "Lightweight YouTube frontend", "Downloading 12 MB of 18 MB", true, 0.66),
            mk("org.videolan.vlc", "VLC", "Plays every video and music file", "Open", false, 0.0),
            mk("app.organicmaps", "Organic Maps", "Offline maps for travellers", "Install", false, 0.0),
            mk("org.telegram.messenger", "Telegram FOSS", "Fast and secure messaging", "Install", false, 0.0),
            mk("de.danoeh.antennapod", "AntennaPod", "Podcast player", "Install", false, 0.0),
        ])));
        let ups = vec![
            mk("org.videolan.vlc", "VLC", "Plays every video and music file", "Update", false, 0.0),
            mk("org.schabi.newpipe", "NewPipe", "Lightweight YouTube frontend", "Updating…", true, 0.9),
            mk("app.organicmaps", "Organic Maps", "Offline maps for travellers", "Waiting…", true, 0.0),
        ];
        g.set_updates(slint::ModelRc::new(slint::VecModel::from(ups)));
        open("store");
        ctx.advance(900);
        ctx.shot("store-apps");
        g.set_updates_open(true);
        ctx.advance(900);
        ctx.shot("store-updates");
        g.set_updates(slint::ModelRc::new(slint::VecModel::from(Vec::<StoreItem>::new())));
        ctx.advance(300);
        ctx.shot("store-updates-none");
        g.set_updates_open(false);
        ctx.advance(600);
        // search
        g.set_query("v".into());
        g.set_results(slint::ModelRc::new(slint::VecModel::from(vec![
            mk("org.videolan.vlc", "VLC", "Plays every video and music file", "Open", false, 0.0),
            mk("app.organicmaps", "Organic Maps", "Offline maps for travellers", "Install", false, 0.0),
        ])));
        ctx.advance(400);
        ctx.shot("store-search");
        g.set_query("zzz".into());
        g.set_results(slint::ModelRc::new(slint::VecModel::from(Vec::<StoreItem>::new())));
        ctx.advance(300);
        ctx.shot("store-search-empty");
        g.set_query("".into());
        // the app page, with three sample screenshots
        let shot_img = |hue: u8| {
            let (w, h) = (150u32, 300u32);
            let mut buf = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(w, h);
            for (i, px) in buf.make_mut_slice().iter_mut().enumerate() {
                let y = (i as u32 / w) * 255 / h;
                *px = slint::Rgb8Pixel { r: hue, g: (40 + y / 3) as u8, b: (220 - y / 2) as u8 };
            }
            slint::Image::from_rgb8(buf)
        };
        g.set_detail(mk("org.videolan.vlc", "VLC", "Plays every video and music file", "Open", false, 0.0));
        g.set_detail_meta("Version 3.6.2  ·  38 MB  ·  VideoLAN  ·  GPL-2.0  ·  Updated 12 Nov 2026".into());
        g.set_detail_desc("VLC is a free and open source cross-platform multimedia player that plays most multimedia files, discs, devices and network streams. Subtitles, chapters, equalizer, picture in picture and audio boost included.".into());
        g.set_detail_shots(slint::ModelRc::new(slint::VecModel::from(vec![shot_img(240), shot_img(120), shot_img(30)])));
        g.set_detail_open(true);
        ctx.advance(900);
        ctx.shot("store-detail");
        g.set_detail(mk("app.organicmaps", "Organic Maps", "Offline maps for travellers", "Downloading 9 MB of 21 MB", true, 0.43));
        g.set_detail_desc("Detailed offline maps for hiking, cycling and driving, with search and turn by turn directions. No ads, no tracking.".into());
        g.set_detail_meta("Version 2026.11  ·  21 MB  ·  Organic Maps  ·  Apache-2.0".into());
        g.set_detail_shots(slint::ModelRc::new(slint::VecModel::from(Vec::<slint::Image>::new())));
        ctx.advance(400);
        ctx.shot("store-detail-busy");
        g.set_detail_open(false);
        ctx.advance(600);
        g.set_tab(1);
        ctx.advance(400);
        ctx.shot("store-linux");
        g.set_tab(2);
        ctx.advance(400);
        ctx.shot("store-system");
        g.invoke_search("ra".into());
        ctx.advance(400);
        ctx.shot("store-search");
        g.invoke_search("".into());
        cheip_shell::ctl_store::open_detail(&ui, "sys:weather");
        ctx.advance(800);
        ctx.shot("store-system-detail");
        g.set_detail_open(false);
        ctx.advance(600);
        ui.global::<AppOpts>().invoke_show("weather".into());
        ctx.advance(400);
        ctx.shot("app-options");
        ui.global::<AppOpts>().set_open(false);
        ctx.advance(600);
        shell.invoke_close_app();
        ctx.advance(800);
        open("phone");
        ctx.advance(900);
        ui.global::<Phone>().set_tab(std::env::var("CHEIP_PHONE_TAB").ok().and_then(|v| v.parse().ok()).unwrap_or(2));
        ctx.advance(400);
        ctx.shot("phone-contacts");
        tap(273.0, 516.0);
        ctx.advance(600);
        ctx.shot("phone-new-contact");
        let (cx, cy) = std::env::var("CHEIP_CHIP").ok().and_then(|v| { let mut i = v.split(','); Some((i.next()?.parse().ok()?, i.next()?.parse().ok()?)) }).unwrap_or((60.0f32, 294.0f32));
        tap(cx, cy);
        ctx.advance(600);
        ctx.shot("phone-country");
        shell.invoke_close_app();
        ctx.advance(800);
        open("messages");
        ctx.advance(900);
        tap(275.0, 588.0);
        ctx.advance(600);
        ctx.shot("messages-new");
        // every Cheip app with its gear, and the options of a few
        if let Ok(mut o) = cheip_shell::controller::OPTIONAL_ON.lock() {
            o.extend(["2048", "tower", "weather", "music", "radio"].map(String::from));
        }
        cheip_shell::ctl_audio::preview(&ui);
        for app in ["camera", "clock", "notes", "calculator", "calendar", "files", "store", "detox", "music", "2048", "tower"] {
            shell.invoke_close_app();
            ctx.advance(500);
            open(app);
            ctx.advance(900);
            ctx.shot(&format!("app-{app}"));
            if app == "calendar" {
                tap(180.0, 490.0);
                ctx.advance(700);
                ctx.shot("calendar-edit");
                tap(330.0, 140.0);
                ctx.advance(200);
                tap(180.0, 100.0);
                ctx.advance(600);
                ui.global::<Cal>().invoke_select(10);
                ctx.advance(400);
                ctx.shot("calendar-empty-day");
                tap(304.0, 584.0);
                ctx.advance(700);
                ctx.shot("calendar-new");
                tap(180.0, 100.0);
                ctx.advance(600);
            }
        }
        for app in ["phone", "browser", "store"] {
            ui.global::<AppOpts>().invoke_show(app.into());
            ctx.advance(600);
            ctx.shot(&format!("options-{app}"));
            ui.global::<AppOpts>().set_open(false);
            ctx.advance(400);
        }
        shell.invoke_close_app();
        ctx.advance(600);
        open("settings");
        ctx.advance(900);
        ui.global::<Settings>().invoke_open_page("devices".into());
        ctx.advance(700);
        ctx.shot("settings-usb");
        let d = |m: &str, n: &str, p: bool, c: bool| cheip_shell::system::BtDev { mac: m.into(), name: n.into(), paired: p, connected: c };
        cheip_shell::ctl_settings::demo_bt(
            &ui,
            vec![
                d("11:22:33:44:55:66", "JBL Flip 4", true, true),
                d("22:33:44:55:66:77", "Car audio", true, false),
                d("33:44:55:66:77:88", "Sony WH-1000XM3", false, false),
            ],
        );
        ctx.advance(700);
        ctx.shot("settings-bluetooth");
        // an outside app opening: the Cheip loader, then its first start note
        shell.invoke_close_app();
        ctx.advance(500);
        open("browser");
        shell.set_wl_app(true);
        shell.set_wl_has_frame(false);
        shell.set_wl_status("Opening…".into());
        ctx.advance(450);
        ctx.shot("app-opening");
        shell.set_wl_status("Starting Android. The first time today takes a minute or two".into());
        ctx.advance(900);
        ctx.shot("app-opening-android");
        return;
    }

    if splash {
        ui.global::<Style>().invoke_set_wallpaper(1);
        for (ms, name) in [(150u64, "boot-1"), (450, "boot-2"), (900, "boot-3"), (1700, "boot-4"), (700, "boot-5")] {
            ctx.advance(ms);
            ctx.shot(name);
        }
        return;
    }
    ctx.advance(600);
    if std::env::var("CHEIP_EMPTY").is_ok() {
        use cheip_shell::{Msg, Notes, Phone};
        ui.global::<Phone>().set_recents(Default::default());
        ui.global::<Phone>().set_contacts(Default::default());
        ui.global::<Msg>().set_threads(Default::default());
        ui.global::<Notes>().set_notes(Default::default());
        for (app, tab, name) in [("phone", 1, "empty-recents"), ("phone", 2, "empty-contacts"), ("messages", 0, "empty-messages"), ("notes", 0, "empty-notes")] {
            open(app);
            ctx.advance(700);
            if app == "phone" { ui.global::<Phone>().set_tab(tab); ctx.advance(200); }
            ctx.shot(name);
            shell.invoke_close_app();
            ctx.advance(600);
        }
        return;
    }
    // CHEIP_CHROME: the system around the apps (shade, three buttons) at
    // this size, for landscape and tablet checks
    if std::env::var("CHEIP_CHROME").is_ok() {
        ctx.advance(600);
        ctx.shot("chrome-lock");
        shell.invoke_unlock();
        ctx.advance(900);
        ctx.shot("chrome-home");
        shell.set_controls_open(true);
        ctx.advance(900);
        ctx.shot("chrome-shade");
        shell.set_controls_open(false);
        ctx.advance(900);
        ui.global::<Sys>().set_nav_buttons(true);
        ctx.advance(300);
        ctx.shot("chrome-home-buttons");
        open("settings");
        ctx.advance(900);
        ctx.shot("chrome-app-buttons");
        // the keyboard over an app (as for an outside app's field), with
        // two copied texts in the clipboard
        ui.global::<cheip_shell::Kbd>().set_clips(slint::ModelRc::new(slint::VecModel::from(vec![slint::SharedString::from("cheipstudio.org"), slint::SharedString::from("See you at 8")])));
        shell.set_wl_app(true);
        shell.set_wl_kb(true);
        ctx.advance(500);
        ctx.shot("chrome-keyboard");
        // a word being typed, its suggestions in place of the edit bar
        for c in ["T", "o", "m", "o", "r", "r"] {
            ui.global::<cheip_shell::Kbd>().invoke_key(c.into());
        }
        cheip_shell::words::show(&ui);
        ctx.advance(500);
        ctx.shot("chrome-keyboard-words");
        ui.global::<cheip_shell::Kbd>().set_typing(false);
        // the always-on clock over the dark screen
        ui.global::<Shell>().set_aod(true);
        ui.global::<Shell>().set_screen_off(true);
        ctx.advance(500);
        ctx.shot("chrome-always-on");
        ui.global::<Shell>().set_screen_off(false);
        ui.global::<Shell>().set_aod(false);
        ctx.advance(500);
        // the emoji: the first page (nothing used yet: the faces), the flags,
        // and one in ordinary text, as in a message that came in
        let kbd = ui.global::<cheip_shell::Kbd>();
        let cols = (ui.window().size().to_logical(ui.window().scale_factor()).width / 46.0) as i32;
        kbd.invoke_emoji_show(0, cols);
        kbd.set_emoji_open(true);
        ctx.advance(500);
        ctx.shot("chrome-keyboard-emoji");
        kbd.invoke_emoji_show(9, cols);
        ctx.advance(500);
        ctx.shot("chrome-keyboard-emoji-flags");
        kbd.set_emoji_open(false);
        kbd.set_clips(slint::ModelRc::new(slint::VecModel::from(vec![slint::SharedString::from("See you at 8 🎉 ❤️ 👍")])));
        kbd.set_clip_open(true);
        ctx.advance(500);
        ctx.shot("chrome-keyboard-emoji-text");
        kbd.set_clip_open(false);
        shell.set_wl_kb(false);
        shell.set_wl_app(false);
        ctx.advance(300);
        shell.invoke_close_app();
        ctx.advance(700);
        shell.set_screen(ScreenId::Switcher);
        ctx.advance(900);
        ctx.shot("chrome-switcher");
        shell.set_screen(ScreenId::Home);
        // the phone's own Home and Back keys chosen: nothing on the screen
        let y = ui.global::<Sys>();
        y.set_has_nav_keys(true);
        y.set_nav_buttons(false);
        y.set_nav_keys(true);
        ctx.advance(600);
        ctx.shot("chrome-home-keys");
        open("settings");
        ctx.advance(700);
        set.invoke_open_page("gestures".into());
        ctx.advance(500);
        ctx.shot("chrome-settings-keys");
        shell.invoke_close_app();
        ctx.advance(600);
        return;
    }
    // CHEIP_ALLAPPS: every system app's first screen (with CHEIP_W/CHEIP_H for
    // landscape and tablet layouts)
    if let Ok(list) = std::env::var("CHEIP_ALLAPPS") {
        if let Ok(mut o) = cheip_shell::controller::OPTIONAL_ON.lock() {
            o.extend(["2048", "tower", "weather", "music", "radio"].map(String::from));
        }
        cheip_shell::ctl_audio::preview(&ui);
        let all = ["settings", "files", "store", "weather", "phone", "messages", "browser", "clock", "calendar", "notes", "calculator", "camera", "music", "radio", "detox", "2048", "tower"];
        for a in all.iter().filter(|a| list.is_empty() || list == "1" || list.split(',').any(|x| x == **a)) {
            open(a);
            ctx.advance(900);
            ctx.shot(&format!("all-{a}"));
            shell.invoke_close_app();
            ctx.advance(700);
        }
        return;
    }
    // CHEIP_APPS: the built-in apps' newer screens (notes checklists, files
    // selection, phone, messages, storage), quickly, for a layout check
    if std::env::var("CHEIP_APPS").is_ok() {
        use slint::platform::PointerEventButton as B;
        let press = |x: f32, y: f32| window.dispatch_event(WindowEvent::PointerPressed { position: slint::LogicalPosition::new(x, y), button: B::Left });
        let release = |x: f32, y: f32| window.dispatch_event(WindowEvent::PointerReleased { position: slint::LogicalPosition::new(x, y), button: B::Left });
        let only = std::env::var("CHEIP_APPS").unwrap_or_default();
        let want = |a: &str| only.is_empty() || only == "1" || only.split(',').any(|x| x == a);
        if want("notes") {
            open("notes");
            ctx.advance(800);
            ctx.shot("apps-notes");
            press(90.0, 200.0); release(90.0, 200.0);
            ctx.advance(800);
            ctx.shot("apps-notes-checklist");
            shell.invoke_close_app();
            ctx.advance(600);
            // left with Home while typing, without the back arrow: a line of
            // the checklist, then a new note. Both stay
            let write = |text: &str| {
                for c in text.chars() {
                    window.dispatch_event(WindowEvent::KeyPressed { text: c.into() });
                    window.dispatch_event(WindowEvent::KeyReleased { text: c.into() });
                }
            };
            let (right, bottom) = (w_px() as f32 / 2.0, h_px() as f32 / 2.0);
            open("notes");
            ctx.advance(800);
            // back in Notes the list shows: the checklist again, then its line
            press(90.0, 200.0); release(90.0, 200.0);
            ctx.advance(800);
            press(100.0, 150.0); release(100.0, 150.0);
            ctx.advance(300);
            write("Oat milk");
            ctx.advance(300);
            ctx.shot("apps-notes-line");
            ctx.advance(300);
            shell.invoke_close_app();
            ctx.advance(1200);
            let kept = ui.global::<Notes>().get_notes().iter().any(|n| n.preview.iter().any(|l| l.text == "Oat milk"));
            assert!(kept, "the line typed before Home is gone");
            open("notes");
            ctx.advance(800);
            press(38.0, 54.0); release(38.0, 54.0);
            ctx.advance(800);
            press(right - 60.0, bottom - 52.0); release(right - 60.0, bottom - 52.0);
            ctx.advance(500);
            press(right - 60.0, bottom - 180.0); release(right - 60.0, bottom - 180.0);
            ctx.advance(800);
            press(100.0, 150.0); release(100.0, 150.0);
            write("Milk and bread");
            ctx.advance(300);
            ctx.shot("apps-notes-typing");
            shell.invoke_close_app();
            ctx.advance(1200);
            let kept = ui.global::<Notes>().get_notes().iter().any(|n| n.body == "Milk and bread");
            assert!(kept, "the note typed before Home is gone");
            open("notes");
            ctx.advance(800);
            press(38.0, 54.0); release(38.0, 54.0);
            ctx.advance(800);
            ctx.shot("apps-notes-kept");
            shell.invoke_close_app();
            ctx.advance(600);
        }
        if want("files") {
            open("files");
            ctx.advance(800);
            ui.global::<cheip_shell::Files>().invoke_open_storage();
            ctx.advance(500);
            ctx.shot("apps-files-folder");
            press(120.0, 125.0);
            ctx.advance(700);
            release(120.0, 125.0);
            ctx.advance(300);
            press(120.0, 189.0); release(120.0, 189.0);
            ctx.advance(400);
            ctx.shot("apps-files-select");
            ui.global::<cheip_shell::Files>().set_busy(true);
            ui.global::<cheip_shell::Files>().set_busy_label("Copying 2 items".into());
            ctx.advance(300);
            ctx.shot("apps-files-busy");
            ui.global::<cheip_shell::Files>().set_busy(false);
            ui.global::<cheip_shell::Files>().invoke_clip("move".into());
            ui.global::<cheip_shell::Files>().set_status("2 items copied".into());
            ctx.advance(400);
            ctx.shot("apps-files-paste");
            ui.global::<cheip_shell::Files>().invoke_cancel_clip();
            shell.invoke_close_app();
            ctx.advance(600);
        }
        if want("phone") {
            use cheip_shell::Phone;
            open("phone");
            ctx.advance(800);
            ui.global::<Phone>().set_tab(0);
            ui.global::<Phone>().set_dial("448".into());
            ui.global::<Phone>().invoke_dial_search("448".into());
            ctx.advance(300);
            ctx.shot("apps-phone-keypad");
            ui.global::<Phone>().set_dial("".into());
            ui.global::<Phone>().set_tab(1);
            ctx.advance(300);
            ctx.shot("apps-phone-recents");
            press(150.0, 170.0); release(150.0, 170.0);
            ctx.advance(600);
            ctx.shot("apps-phone-sheet");
            ui.global::<Phone>().set_tab(2);
            ctx.advance(600);
            ctx.shot("apps-phone-contacts");
            ui.global::<Phone>().invoke_call("+393331234567".into());
            ctx.advance(700);
            ui.global::<Phone>().set_call_muted(true);
            ctx.advance(300);
            ctx.shot("apps-phone-call");
            ui.global::<Phone>().invoke_hangup();
            ctx.advance(600);
            shell.invoke_close_app();
            ctx.advance(600);
        }
        if want("messages") {
            open("messages");
            ctx.advance(800);
            ctx.shot("apps-messages");
            // multi-select: a long press on one conversation, a tap on another
            press(150.0, 136.0);
            ctx.advance(700);
            release(150.0, 136.0);
            ctx.advance(300);
            press(150.0, 214.0); release(150.0, 214.0);
            ctx.advance(400);
            ctx.shot("apps-messages-select");
            ui.global::<cheip_shell::Msg>().invoke_clear_selection();
            ctx.advance(400);
            press(150.0, 136.0); release(150.0, 136.0);
            ctx.advance(800);
            ctx.shot("apps-messages-thread");
            ui.global::<cheip_shell::Msg>().invoke_select_msg(0);
            ui.global::<cheip_shell::Msg>().invoke_select_msg(2);
            ctx.advance(400);
            ctx.shot("apps-messages-thread-select");
            ui.global::<cheip_shell::Msg>().invoke_clear_selection();
            shell.invoke_close_app();
            ctx.advance(600);
        }
        if want("storage") {
            open("settings");
            ctx.advance(800);
            ui.global::<cheip_shell::Settings>().set_page("storage".into());
            ui.global::<cheip_shell::Settings>().invoke_storage_scan();
            ctx.advance(800);
            ctx.shot("apps-storage");
        }
        return;
    }
    if std::env::var("CHEIP_SETUP").is_ok() {
        let g = ui.global::<cheip_shell::Setup>();
        g.set_show(true);
        for step in [0, 5, 1, 2] {
            g.set_step(step);
            ctx.advance(500);
            ctx.shot(&format!("setup-{step}"));
        }
        g.set_step(5);
        ctx.advance(300);
        cheip_shell::ctl_clock::open_zone_picker(&ui);
        ctx.advance(700);
        ctx.shot("setup-zone-list");
        ui.global::<cheip_shell::Clock>().set_city_picking(false);
        g.set_show(false);
        shell.invoke_unlock();
        ctx.advance(500);
        ui.global::<cheip_shell::Settings>().invoke_open_page("datetime".into());
        open("settings");
        ctx.advance(900);
        ctx.shot("settings-datetime");
        return;
    }
    ctx.advance(600);
    // CHEIP_SITE: the website gallery. Only what the Lumia runs today: no Wi-Fi or cell icons
    // CHEIP_OPENTEST: open one app, close it, open another: the second must grow from its own icon
    if std::env::var("CHEIP_OPENTEST").is_ok() {
        shell.invoke_unlock();
        ctx.advance(900);
        shell.invoke_open_app("clock".into(), 260.0, 120.0, 56.0);
        ctx.advance(600);
        shell.invoke_close_app();
        ctx.advance(600);
        shell.invoke_open_app("files".into(), 30.0, 120.0, 56.0);
        ctx.shot("open-0");
        for ms in [16u64, 60, 100, 150] {
            ctx.advance(ms);
            ctx.shot(&format!("open-{ms}"));
        }
        return;
    }
    // CHEIP_NIGHT: the screens changed in 0.4.75
    if std::env::var("CHEIP_NIGHT").is_ok() {
        shell.invoke_unlock();
        ctx.advance(900);
        ctx.shot("home");
        let clk = ui.global::<cheip_shell::Clock>();
        clk.set_timer_state(1);
        clk.set_timer_label("4:32".into());
        clk.set_next_alarm("Mon 07:00".into());
        shell.set_controls_open(true);
        ctx.advance(900);
        ctx.shot("controls");
        shell.set_controls_open(false);
        clk.set_timer_state(0);
        ctx.advance(600);
        shell.invoke_open_app("calendar".into(), 100.0, 300.0, 56.0);
        ctx.advance(900);
        ctx.shot("calendar");
        shell.invoke_close_app();
        ctx.advance(600);
        clk.set_tab(1);
        shell.invoke_open_app("clock".into(), 100.0, 300.0, 56.0);
        ctx.advance(900);
        ctx.shot("worldclock");
        clk.invoke_city_add();
        ctx.advance(600);
        ctx.shot("citypicker");
        clk.set_city_picking(false);
        shell.invoke_close_app();
        ctx.advance(600);
        let g = ui.global::<cheip_shell::Setup>();
        g.set_show(true);
        for step in 1..3 {
            g.set_step(step);
            ctx.advance(600);
            ctx.shot(&format!("setup-{step}"));
        }
        return;
    }
    // CHEIP_SWTEST: the app switcher and a password field
    if std::env::var("CHEIP_SWTEST").is_ok() {
        shell.invoke_unlock();
        ctx.advance(900);
        for (a, mb) in [("files", 38), ("notes", 21), ("calculator", 9)] {
            cheip_shell::ctl_mem::seed(a, mb);
        }
        for a in ["clock", "files", "settings", "calculator", "notes"] {
            shell.invoke_open_app(a.into(), 100.0, 300.0, 56.0);
            ctx.advance(600);
            shell.invoke_close_app();
            ctx.advance(500);
        }
        cheip_shell::ctl_mem::mark_killed("files");
        ui.global::<cheip_shell::Sys>().set_mem_used(782);
        ui.global::<cheip_shell::Sys>().set_mem_total(1024);
        shell.set_screen(ScreenId::Switcher);
        ctx.advance(900);
        ctx.shot("switcher");
        shell.invoke_close_recent("notes".into());
        ctx.advance(300);
        ctx.shot("switcher-freed");
        shell.set_screen(ScreenId::Home);
        ctx.advance(900);
        // a folder: the second app dropped on the first
        shell.invoke_merge_apps(1, 0);
        ctx.advance(600);
        shell.invoke_merge_apps(1, 0);
        ctx.advance(600);
        ctx.shot("home-folder");
        let first = shell.get_apps().row_data(0).map(|a| a.id).unwrap_or_default();
        shell.invoke_open_folder(first);
        ctx.advance(800);
        ctx.shot("folder-open");
        shell.set_folder_open(false);
        ctx.advance(400);
        // the big widget
        ui.global::<cheip_shell::Sys>().set_w_hero(true);
        ctx.advance(700);
        ctx.shot("home-hero");
        shell.set_edit_mode(true);
        ctx.advance(300);
        ui.global::<cheip_shell::Sys>().set_hero_sheet(true);
        ctx.advance(600);
        ctx.shot("hero-sheet");
        ui.global::<cheip_shell::Sys>().set_hero_sheet(false);
        shell.set_edit_mode(false);
        ctx.advance(400);
        // two volume bars while music plays
        ui.global::<cheip_shell::Sys>().set_media_active(true);
        ui.global::<cheip_shell::Sys>().set_media_volume(0.7);
        shell.set_volume_hud(true);
        ctx.advance(600);
        ctx.shot("volume-two");
        // all of them, alarms too
        shell.set_volume_more(true);
        ctx.advance(600);
        ctx.shot("volume-all");
        shell.set_volume_hud(false);
        cheip_shell::controller::toast(&ui, "File transfer on: the computer sees the phone");
        ctx.advance(600);
        ctx.shot("snackbar");
        ctx.advance(3000);
        // Battery page
        shell.invoke_open_app("settings".into(), 100.0, 300.0, 56.0);
        ctx.advance(900);
        ui.global::<cheip_shell::Settings>().invoke_open_page("battery".into());
        ctx.advance(300);
        cheip_shell::ctl_battery::demo(&ui);
        ctx.advance(600);
        ctx.shot("battery");
        ui.global::<cheip_shell::Sys>().set_standby_sheet(true);
        ctx.advance(600);
        ctx.shot("battery-standby");
        ui.global::<cheip_shell::Sys>().set_standby_sheet(false);
        shell.invoke_close_app();
        ctx.advance(600);
        // Detox on the lock screen
        ui.global::<DetoxG>().set_active(true);
        shell.set_screen(ScreenId::Lock);
        ctx.advance(900);
        ctx.shot("lock-detox");
        return;
    }
    if std::env::var("CHEIP_SITE").is_ok() {
        let sys = ui.global::<cheip_shell::Sys>();
        sys.set_has_wifi(false);
        sys.set_has_cell(false);
        sys.set_wifi_on(false);
        let style = ui.global::<Style>();
        style.invoke_set_icon_pack(0);
        style.invoke_set_icon_shape(2);
        style.invoke_set_wallpaper(1);
        ctx.advance(800);
        ctx.shot("lock");
        shell.invoke_unlock();
        ctx.advance(900);
        for w in 0..5 {
            style.invoke_set_wallpaper(w);
            ctx.advance(900);
            ctx.shot(&format!("wp{w}"));
        }
        for (pack, wp) in [(1, 4), (2, 2), (3, 0), (3, 3)] {
            style.invoke_set_wallpaper(wp);
            style.invoke_set_icon_pack(pack);
            ctx.advance(900);
            ctx.shot(&format!("pack{pack}-wp{wp}"));
        }
        style.invoke_set_icon_pack(0);
        for shape in [0, 1, 3, 4] {
            style.invoke_set_icon_shape(shape);
            ctx.advance(700);
            ctx.shot(&format!("shape{shape}"));
        }
        style.invoke_set_icon_shape(2);
        style.invoke_set_wallpaper(1);
        ctx.advance(800);
        shell.set_controls_open(true);
        ctx.advance(900);
        ctx.shot("controls");
        shell.set_controls_open(false);
        ctx.advance(700);
        open("settings");
        ctx.advance(800);
        ctx.shot("settings");
        set.invoke_open_page("style".into());
        ctx.advance(700);
        ctx.shot("style");
        set.invoke_open_page("".into());
        shell.invoke_close_app();
        ctx.advance(600);
        cheip_shell::ctl_files::index(&ui, &st, false);
        open("files");
        ctx.advance(800);
        let files = ui.global::<Files>();
        files.invoke_open_category("downloads".into());
        ctx.advance(300);
        let i = st.borrow().fx.list.iter().position(|e| e.name.ends_with(".apk")).unwrap_or(0) as i32;
        files.invoke_open(i);
        ctx.advance(900);
        ctx.shot("apk-sheet");
        files.set_apk_shown(false);
        files.invoke_open_category("images".into());
        {
            let list = st.borrow().fx.list.clone();
            let res = cheip_shell::ctl_files::build_meta(&list);
            let mut s = st.borrow_mut();
            cheip_shell::ctl_files::apply_meta(&ui, &mut s, res);
        }
        ctx.advance(400);
        ctx.shot("gallery");
        shell.invoke_close_app();
        ctx.advance(600);
        for (app, name) in [("clock", "clock"), ("calendar", "calendar"), ("calculator", "calculator"), ("notes", "notes")] {
            open(app);
            ctx.advance(900);
            ctx.shot(name);
            shell.invoke_close_app();
            ctx.advance(600);
        }
        style.invoke_set_theme(1);
        style.invoke_set_wallpaper(0);
        ctx.advance(900);
        ctx.shot("light-home");
        open("settings");
        ctx.advance(800);
        ctx.shot("light-settings");
        return;
    }
    if std::env::var("CHEIP_M3").is_ok() {
        let style = ui.global::<Style>();
        let clock = ui.global::<Clock>();
        style.invoke_set_wallpaper(1);
        ctx.advance(800);
        ctx.shot("m3-lock");
        if std::env::var("CHEIP_APK").is_ok() {
            shell.invoke_unlock();
            cheip_shell::ctl_files::index(&ui, &st, false);
            open("files");
            ctx.advance(800);
            let files = ui.global::<Files>();
            files.invoke_open_category("downloads".into());
            ctx.advance(300);
            ctx.shot("apk-downloads");
            let i = st.borrow().fx.list.iter().position(|e| e.name.ends_with(".apk")).unwrap_or(0) as i32;
            files.invoke_open(i);
            ctx.advance(900);
            ctx.shot("apk-sheet");
            files.invoke_apk_install();
            ctx.advance(400);
            ctx.shot("apk-installing");
            ctx.advance(1000);
            ctx.advance(800);
            ctx.shot("apk-done");
            files.set_apk_shown(false);
            shell.invoke_close_app();
            ctx.advance(800);
            ctx.shot("apk-home");
            return;
        }
        shell.invoke_unlock();
        ctx.advance(900);
        ctx.shot("m3-home");
        shell.set_controls_open(true);
        ctx.advance(900);
        ctx.shot("m3-controls");
        shell.set_controls_open(false);
        ctx.advance(700);
        open("settings");
        ctx.advance(800);
        ctx.shot("m3-settings");
        // Settings search: results from every page
        set.set_query("bright".into());
        set.invoke_search("bright".into());
        ctx.advance(500);
        ctx.shot("m3-settings-search");
        set.set_query("".into());
        set.invoke_search("".into());
        ctx.advance(300);
        set.invoke_open_page("style".into());
        ctx.advance(700);
        ctx.shot("m3-style");
        set.invoke_open_page("display".into());
        ctx.advance(700);
        ctx.shot("m3-display");
        set.invoke_open_page("".into());
        shell.invoke_close_app();
        ctx.advance(600);
        open("clock");
        ctx.advance(800);
        ctx.shot("m3-alarms");
        clock.set_city_mode(0);
        clock.invoke_city_choose("Tokyo".into());
        clock.invoke_city_choose("New York".into());
        clock.set_tab(1);
        ctx.advance(500);
        ctx.shot("m3-worldclock");
        clock.set_tab(2);
        clock.set_timer_input("500".into());
        ctx.advance(500);
        ctx.shot("m3-timer-input");
        clock.invoke_timer_start();
        ctx.advance(400);
        std::thread::sleep(std::time::Duration::from_millis(1300));
        ctx.advance(200);
        ctx.shot("m3-timer");
        clock.invoke_timer_reset();
        clock.set_tab(3);
        clock.invoke_sw_toggle();
        std::thread::sleep(std::time::Duration::from_millis(700));
        clock.invoke_sw_lap();
        std::thread::sleep(std::time::Duration::from_millis(900));
        ctx.advance(300);
        ctx.shot("m3-stopwatch");
        clock.invoke_sw_toggle();
        clock.set_ring_kind("alarm".into());
        clock.set_ring_label("Work".into());
        clock.set_ring_time("07:00".into());
        clock.set_ringing(true);
        ctx.advance(800);
        ctx.shot("m3-ringing");
        clock.set_ringing(false);
        shell.invoke_close_app();
        ctx.advance(700);
        // Tema chiaro e altro sfondo
        style.invoke_set_theme(1);
        style.invoke_set_wallpaper(0);
        ctx.advance(800);
        ctx.shot("m3-home-light");
        shell.set_controls_open(true);
        ctx.advance(900);
        ctx.shot("m3-controls-light");
        shell.set_controls_open(false);
        ctx.advance(700);
        open("settings");
        ctx.advance(800);
        ctx.shot("m3-settings-light");
        set.invoke_open_page("".into());
        shell.invoke_close_app();
        ctx.advance(600);
        open("clock");
        clock.set_tab(0);
        ctx.advance(800);
        ctx.shot("m3-alarms-light");
        shell.invoke_close_app();
        ctx.advance(600);
        style.invoke_set_icon_pack(1);
        style.invoke_set_icon_shape(1);
        style.invoke_set_wallpaper(2);
        ctx.advance(800);
        ctx.shot("m3-home-colorful");
        style.invoke_set_theme(0);
        style.invoke_set_icon_pack(0);
        style.invoke_set_icon_shape(3);
        style.invoke_set_wallpaper(3);
        ctx.advance(800);
        ctx.shot("m3-home-bloom");
        return;
    }
    ctx.shot("blocco");

    shell.invoke_unlock();
    ctx.advance(800);
    ctx.shot("home");
    if std::env::var("CHEIP_BATTERY").is_ok() {
        let sys = ui.global::<Sys>();
        for (n, lv, ch, eco) in [("78", 78, false, false), ("100", 100, false, false), ("54c", 54, true, false), ("12", 12, false, false), ("40s", 40, false, true), ("5c", 5, true, false)] {
            sys.set_battery(lv); sys.set_charging(ch); sys.set_eco_on(eco);
            ctx.advance(900);
            ctx.shot(&format!("bat-{n}"));
        }
        return;
    }

    shell.set_searching(true);
    ctx.advance(300);
    ctx.shot("ricerca");
    shell.set_searching(false);

    shell.invoke_open_app("phone".into(), 152.0, 530.0, 48.0);
    ctx.advance(80);
    ctx.shot("apertura-app");
    ctx.advance(700);
    ui.global::<Phone>().set_dial("3331234".into());
    ctx.advance(400);
    ctx.shot("telefono");
    ui.global::<Phone>().set_dial("".into());
    ui.global::<Phone>().set_tab(1);
    ctx.advance(200);
    ctx.shot("telefono-recenti");
    ui.global::<Phone>().invoke_call("+393331234567".into());
    ctx.advance(700);
    ctx.shot("chiamata");
    ui.global::<Phone>().set_call_pad(true);
    ui.global::<Phone>().set_call_tones("1#".into());
    ctx.advance(500);
    ctx.shot("chiamata-tastierino");
    ui.global::<Phone>().set_call_pad(false);
    ui.global::<Phone>().invoke_hangup();
    ctx.advance(700);

    shell.invoke_close_app();
    ctx.advance(600);
    open("messages");
    ctx.advance(700);
    ctx.shot("messaggi");
    ui.global::<Msg>().invoke_open_thread("+393331234567".into());
    ctx.advance(300);
    ctx.shot("conversazione");
    ui.global::<Msg>().invoke_close_thread();

    // Cheip Web: the native bar, address field, tabs and menu (the page
    // itself is WebKit's, its screenshots come from the browser test in CI)
    shell.invoke_close_app();
    ctx.advance(600);
    {
        let w = ui.global::<WebG>();
        w.set_url("https://en.wikipedia.org/wiki/Nokia_Lumia_735".into());
        w.set_host("en.wikipedia.org".into());
        w.set_title("Nokia Lumia 735".into());
        w.set_loading(true);
        w.set_progress(0.6);
        w.set_can_back(true);
        let t = |a: &str, h: &str| WebTab { title: a.into(), host: h.into(), url: format!("https://{h}/").into() };
        w.set_tabs(slint::ModelRc::new(slint::VecModel::from(vec![t("Nokia Lumia 735", "en.wikipedia.org"), t("Cheip OS", "cheipstudio-cmyk.github.io"), t("Weather in Sesto Calende", "html.duckduckgo.com")])));
        w.set_cur(0);
        w.set_suggestions(slint::ModelRc::new(slint::VecModel::from(vec![
            WebTab { title: "lumia".into(), host: "Search".into(), url: "".into() },
            t("Nokia Lumia 735", "en.wikipedia.org"),
            t("Lumia 735 specs", "gsmarena.com"),
        ])));
    }
    open("browser");
    ctx.advance(900);
    ctx.shot("browser");
    ui.global::<WebG>().set_menu_open(true);
    ctx.advance(600);
    ctx.shot("browser-menu");
    ui.global::<WebG>().set_menu_open(false);
    ui.global::<WebG>().set_tabs_open(true);
    ctx.advance(600);
    ctx.shot("browser-tabs");
    ui.global::<WebG>().set_tabs_open(false);
    ui.global::<WebG>().set_editing(true);
    ctx.advance(800);
    ctx.shot("browser-address");
    ui.global::<WebG>().set_editing(false);
    // games and weather (added from the Store)
    if let Ok(mut o) = cheip_shell::controller::OPTIONAL_ON.lock() {
        o.extend(["2048".to_string(), "tower".to_string(), "weather".to_string()]);
    }
    if let Ok(mut o) = cheip_shell::controller::OPTIONAL_ON.lock() {
        o.extend(["music".to_string(), "radio".to_string()]);
    }
    cheip_shell::ctl_audio::preview(&ui);
    for app in ["music", "radio"] {
        shell.invoke_close_app();
        ctx.advance(500);
        open(app);
        ctx.advance(900);
        ctx.shot(app);
    }
    ui.global::<Audio>().set_full(true);
    ctx.advance(600);
    ctx.shot("now-playing");
    ui.global::<Audio>().set_full(false);
    cheip_shell::ctl_weather::preview(&ui);
    shell.invoke_close_app();
    ctx.advance(500);
    open("weather");
    ctx.advance(300);
    ui.global::<Weather>().set_adding(false);
    ui.global::<Weather>().set_loading(false);
    cheip_shell::ctl_weather::preview(&ui);
    ctx.advance(900);
    ctx.shot("weather");
    // 2048: a few moves, then the frame in the middle of a slide
    shell.invoke_close_app();
    ctx.advance(500);
    for d in [0, 2, 1, 3, 0, 2, 0, 2, 1, 2] {
        ui.global::<Games>().invoke_tw_swipe(d);
        ctx.advance(300);
    }
    open("2048");
    ctx.advance(900);
    ctx.shot("2048");
    ui.global::<Games>().invoke_tw_swipe(3);
    ctx.advance(60);
    ctx.shot("2048-move");
    ctx.advance(600);
    // Tower: start screen, a tower in progress, the end
    shell.invoke_close_app();
    ctx.advance(500);
    open("tower");
    ctx.advance(900);
    ctx.shot("tower-start");
    cheip_shell::ctl_games::preview_tower(&ui, 11);
    ctx.advance(900);
    ctx.shot("tower");
    ui.global::<Games>().invoke_tower_tap();
    ctx.advance(250);
    ctx.shot("tower-cut");
    ctx.advance(900);
    shell.invoke_close_app();
    ctx.advance(600);
    cheip_shell::ctl_files::index(&ui, &st, false);
    open("files");
    ctx.advance(700);
    ctx.shot("files");
    let files = ui.global::<Files>();
    let meta = |cat: &str| {
        files.invoke_open_category(cat.into());
        let list = st.borrow().fx.list.clone();
        let res = cheip_shell::ctl_files::build_meta(&list);
        let mut s = st.borrow_mut();
        cheip_shell::ctl_files::apply_meta(&ui, &mut s, res);
    };
    meta("images");
    ctx.advance(300);
    ctx.shot("gallery");
    files.invoke_open(3);
    ctx.advance(300);
    ctx.shot("photo");
    files.invoke_close_viewer();
    meta("videos");
    ctx.advance(300);
    ctx.shot("videos");
    files.invoke_open(0);
    ctx.advance(1200);
    files.set_pos_label("1:12".into());
    files.set_dur_label("3:23".into());
    files.set_progress(0.35);
    ctx.shot("video-player");
    files.invoke_close_viewer();
    meta("audio");
    files.invoke_open(0);
    ctx.advance(1500);
    std::thread::sleep(std::time::Duration::from_millis(1200));
    ctx.advance(600);
    files.set_pos_label("1:12".into());
    files.set_dur_label("3:07".into());
    files.set_progress(0.38);
    ctx.shot("music-player");
    files.set_audio_full(false);
    ctx.advance(300);
    ctx.shot("music");
    files.invoke_stop_audio();
    meta("documents");
    ctx.advance(300);
    ctx.shot("documents");
    let pdf_idx = st.borrow().fx.list.iter().position(|e| e.name.ends_with(".pdf")).unwrap_or(0) as i32;
    files.invoke_open(pdf_idx);
    ctx.advance(300);
    ctx.shot("pdf");
    files.invoke_close_viewer();
    let doc_idx = st.borrow().fx.list.iter().position(|e| e.name.ends_with(".docx")).unwrap_or(0) as i32;
    files.invoke_open(doc_idx);
    ctx.advance(300);
    ctx.shot("docx");
    files.invoke_close_viewer();
    files.invoke_open_home();

    shell.invoke_close_app();
    ctx.advance(600);
    open("settings");
    ctx.advance(700);
    ctx.shot("impostazioni");
    set.set_page("wifi".into());
    ctx.advance(300);
    ctx.shot("wifi");
    set.set_page("".into());

    shell.invoke_close_app();
    ctx.advance(600);
    {
        let sys = ui.global::<cheip_shell::Sys>();
        let secs: Vec<cheip_shell::LogSection> = [
            ("Battery & charging", "64% plugged in\npower [bif:Charging,dcin:on0,usbin:on1] vbat 3912mV\nsmbb-bif: max 1000000 status Charging health Good"),
            ("Performance", "cpu 0-3 787/787 MHz performance\nload 0.42 0.30 0.21\nlongest UI stall 34 ms"),
            ("Wi-Fi", "net [lo,usb0,wlan0]\ncopied wcnss.mbn"),
            ("USB", "usb udc[ci_hdrc.0=configured]"),
        ].iter().map(|(t, b)| cheip_shell::LogSection { title: (*t).into(), body: (*b).into() }).collect();
        sys.set_log_sections(slint::ModelRc::new(slint::VecModel::from(secs)));
    }
    open("log");
    ctx.advance(700);
    ctx.shot("log");
    shell.invoke_close_app();
    ctx.advance(600);
    open("calendar");
    ctx.advance(700);
    ctx.shot("calendario");
    shell.invoke_close_app();
    ctx.advance(600);
    open("notes");
    ctx.advance(700);
    ctx.shot("note");
    shell.invoke_close_app();
    ctx.advance(600);
    open("calculator");
    ctx.advance(300);
    for k in ["1", "2", "8", "×", "3", "+", "4", "5"] { ui.global::<cheip_shell::Calc>().invoke_key(k.into()); }
    ctx.advance(400);
    ctx.shot("calcolatrice");

    shell.invoke_close_app();
    ctx.advance(600);
    shell.set_controls_open(true);
    ctx.advance(700);
    ctx.shot("controlli");
    shell.set_controls_open(false);
    ctx.advance(700);
    shell.set_screen(ScreenId::Switcher);
    ctx.advance(700);
    ctx.shot("app-aperte");
    {
        use slint::platform::PointerEventButton as B;
        let at = |x: f32, y: f32| slint::LogicalPosition::new(x, y);
        // a card half thrown to the right
        window.dispatch_event(WindowEvent::PointerPressed { position: at(180.0, 330.0), button: B::Left });
        for dx in [12.0, 40.0, 80.0, 110.0] {
            window.dispatch_event(WindowEvent::PointerMoved { position: at(180.0 + dx, 332.0) });
            ctx.advance(16);
        }
        ctx.advance(100);
        ctx.shot("app-swipe");
        window.dispatch_event(WindowEvent::PointerReleased { position: at(290.0, 332.0), button: B::Left });
        ctx.advance(600);
        // scrolling back through the stack
        window.dispatch_event(WindowEvent::PointerPressed { position: at(180.0, 300.0), button: B::Left });
        for dy in [12.0, 50.0, 100.0, 150.0] {
            window.dispatch_event(WindowEvent::PointerMoved { position: at(181.0, 300.0 + dy) });
            ctx.advance(16);
        }
        ctx.advance(100);
        ctx.shot("app-scroll");
        window.dispatch_event(WindowEvent::PointerReleased { position: at(181.0, 450.0), button: B::Left });
        ctx.advance(800);
        ctx.shot("app-scrolled");
    }

    // Tavola riassuntiva
    let (tw, th) = (w_px() / 2, h_px() / 2);
    let cols = 7u32;
    let rows = (ctx.frames.len() as u32).div_ceil(cols);
    let gap = 24u32;
    let mut sheet = image::RgbImage::from_pixel(cols * tw + (cols + 1) * gap, rows * th + (rows + 1) * gap, image::Rgb([24, 24, 24]));
    for (i, f) in ctx.frames.iter().enumerate() {
        let small = image::imageops::resize(f, tw, th, image::imageops::FilterType::Triangle);
        let (c, r) = (i as u32 % cols, i as u32 / cols);
        image::imageops::overlay(&mut sheet, &small, (gap + c * (tw + gap)) as i64, (gap + r * (th + gap)) as i64);
    }
    sheet.save(format!("{out}/00-panoramica.png")).unwrap();
    println!("{out}/00-panoramica.png");
}

fn live_tiles(ui: &AppWindow, ctx: &mut Ctx) {
    use slint::platform::PointerEventButton as B;
    let window = ctx.window.clone();
    let at = slint::LogicalPosition::new;
    let press = |x: f32, y: f32| window.dispatch_event(WindowEvent::PointerPressed { position: at(x, y), button: B::Left });
    let to = |x: f32, y: f32| window.dispatch_event(WindowEvent::PointerMoved { position: at(x, y) });
    let release = |x: f32, y: f32| window.dispatch_event(WindowEvent::PointerReleased { position: at(x, y), button: B::Left });
    let (w, h) = (w_px() as f32 / 2.0, h_px() as f32 / 2.0);
    let (shell, tiles, sys, style) = (ui.global::<Shell>(), ui.global::<Tiles>(), ui.global::<Sys>(), ui.global::<cheip_shell::Style>());
    // pictures drawn in `ms`, only those the window asks for itself
    let frames = |ctx: &Ctx, ms: u64| {
        let mut buf = vec![PremultipliedRgbaColor::default(); (w_px() * h_px()) as usize];
        (0..ms / 16)
            .filter(|_| {
                ctx.clock.set(ctx.clock.get() + Duration::from_millis(16));
                slint::platform::update_timers_and_animations();
                window.draw_if_needed(|r| { r.render(&mut buf, w_px() as usize); })
            })
            .count()
    };
    // the middle of a tile, on the screen (the page is not scrolled)
    let find = |id: &str| tiles.get_items().iter().position(|t| t.id == id).unwrap_or_else(|| panic!("no tile {id}"));
    let middle = |id: &str| {
        let t = tiles.get_items().row_data(find(id)).unwrap();
        let cols = if w < h { if tiles.get_more() { 6.0 } else { 4.0 } } else { 2.0 * (w / if tiles.get_more() { 112.0 } else { 160.0 }).round() };
        let step = (w - 12.0) / cols;
        (8.0 + (t.x as f32 + t.w as f32 / 2.0) * step, 40.0 + (t.y as f32 + t.h as f32 / 2.0) * step)
    };

    let wx = ui.global::<Weather>();
    wx.set_temp("8°".into());
    wx.set_place("Sesto Calende".into());
    wx.set_desc("Mostly sunny".into());
    wx.set_feels("Feels like 6°".into());
    ui.global::<Clock>().set_next_alarm("07:00".into());
    sys.set_bat_time("About 9 hours left".into());
    ctx.advance(1500);
    shell.invoke_unlock();
    ctx.advance(800);
    // two apps added from the Store, whose tiles have something to say
    *cheip_shell::controller::OPTIONAL_ON.lock().unwrap() = vec!["weather".into(), "music".into()];
    ctx.shot("tiles-off");
    sys.invoke_pref("tiles".into(), 1);
    let put = |id: &str, x: i32, y: i32| {
        tiles.invoke_drag_start(find(id) as i32);
        tiles.invoke_drag_to(x, y);
        tiles.invoke_drag_end();
    };
    ctx.advance(900);
    ctx.shot("tiles-default");

    // nothing touched: a tile turns now and then, one at a time, and between
    // two turns nothing is drawn
    ctx.advance(200);
    let gen = tiles.get_gen();
    let quiet = frames(ctx, 4000);
    let turning = frames(ctx, 24_000);
    println!("TILES frames in 4 s before a turn: {quiet}, in 24 s with turns: {turning}, turns: {}", tiles.get_gen() - gen);
    assert_eq!(quiet, 0, "the tiles page draws while nothing changes");
    assert!(tiles.get_gen() > gen, "no tile turns");
    ctx.advance(800);
    ctx.shot("tiles-turned");
    // half way through a turn
    let g = tiles.get_gen();
    for _ in 0..600 {
        if tiles.get_gen() != g { break; }
        frames(ctx, 16);
    }
    frames(ctx, 160);
    ctx.shot("tiles-turning");
    ctx.advance(1000);
    // left alone they come to rest
    frames(ctx, 120_000);
    let g = tiles.get_gen();
    assert_eq!(frames(ctx, 60_000), 0, "the tiles never rest");
    assert_eq!(tiles.get_gen(), g);
    // covered, dark or without animations: no turn at all
    let still = |ctx: &Ctx, what: &str| {
        frames(ctx, 1500);
        let g = tiles.get_gen();
        frames(ctx, 20_000);
        assert_eq!(tiles.get_gen(), g, "tiles turn: {what}");
    };
    shell.set_controls_open(true);
    still(ctx, "under the quick settings");
    shell.set_controls_open(false);
    ctx.advance(800);
    shell.invoke_open_app("notes".into(), 152.0, 300.0, 56.0);
    still(ctx, "under an app");
    shell.invoke_close_app();
    ctx.advance(900);
    ui.global::<cheip_shell::Theme>().set_lite(true);
    frames(ctx, 1500);
    assert_eq!(frames(ctx, 60_000), 0, "with animations off something is drawn");
    ui.global::<cheip_shell::Theme>().set_lite(false);

    // music with a cover
    let a = ui.global::<Audio>();
    let mut cover = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(240, 240);
    for (i, p) in cover.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = (i as i32 % 240 - 120, i as i32 / 240 - 120);
        let ring = ((x * x + y * y) as f32).sqrt() as i32 / 22 % 2 == 0;
        *p = if ring { slint::Rgb8Pixel::new(240, 120, 60) } else { slint::Rgb8Pixel::new(60, 40, 110) };
    }
    a.set_title("Night Drive".into());
    a.set_sub("Second Dream".into());
    a.set_art(slint::Image::from_rgb8(cover));
    a.set_has_art(true);
    a.set_active(true);
    a.set_playing(true);
    ctx.advance(300);

    // weather and music at the top, then the calendar at its largest
    put("weather", 0, 0);
    put("music", 2, 0);
    ctx.advance(900);
    ctx.shot("tiles-music-weather");
    // the player's buttons on its tile: they play, and open nothing; the
    // rest of the tile opens the app
    {
        let done = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
        let d = done.clone();
        a.on_toggle(move || d.borrow_mut().push('p'));
        let d = done.clone();
        a.on_next(move || d.borrow_mut().push('n'));
        let d = done.clone();
        a.on_prev(move || d.borrow_mut().push('b'));
        // from the bottom right corner of the tile
        let tap = |ctx: &Ctx, dx: f32, dy: f32| {
            let t = tiles.get_items().row_data(find("music")).unwrap();
            let ((mx, my), (_, top)) = (middle("music"), middle(tiles.get_items().row_data(0).unwrap().id.as_str()));
            let step = (w - 12.0) / if w < h { 4.0 } else { 2.0 * (w / 160.0).round() };
            assert!(my < h - 40.0 && top > 0.0);
            let (x, y) = (mx + t.w as f32 * step / 2.0 - 4.0 - dx, my + t.h as f32 * step / 2.0 - 4.0 - dy);
            press(x, y);
            ctx.advance(130);
            release(x, y);
            ctx.advance(300);
        };
        while tiles.get_items().row_data(find("music")).unwrap().size != 1 { tiles.invoke_resize(find("music") as i32); }
        ctx.advance(600);
        ctx.shot("tiles-music-medium");
        tap(ctx, 30.0, 30.0);
        assert_eq!(*done.borrow(), "p");
        while tiles.get_items().row_data(find("music")).unwrap().size != 2 { tiles.invoke_resize(find("music") as i32); }
        ctx.advance(600);
        ctx.shot("tiles-music-wide");
        tap(ctx, 130.0, 30.0);
        tap(ctx, 80.0, 30.0);
        tap(ctx, 30.0, 30.0);
        assert_eq!(*done.borrow(), "pbpn");
        assert!(!shell.get_app_open(), "a button of the player opens the app");
        a.set_live(true);
        tap(ctx, 30.0, 30.0);
        a.set_live(false);
        assert_eq!(*done.borrow(), "pbpnp", "a station has only play and stop");
        tap(ctx, 80.0, 100.0);
        ctx.advance(700);
        assert!(shell.get_app_open(), "the tile beside the buttons opens nothing");
        shell.invoke_close_app();
        ctx.advance(900);
        assert_eq!(*done.borrow(), "pbpnp");
    }
    put("calendar", 0, 0);
    for _ in 0..4 {
        if tiles.get_items().row_data(find("calendar")).unwrap().size == 3 { break; }
        tiles.invoke_resize(find("calendar") as i32);
    }
    ctx.advance(900);
    ctx.shot("tiles-large");
    while tiles.get_items().row_data(find("calendar")).unwrap().size != 2 {
        tiles.invoke_resize(find("calendar") as i32);
    }
    put("phone", 0, 0);
    put("messages", 2, 0);
    ctx.advance(900);

    // see-through, light, black, six columns
    sys.invoke_pref("tiles_glass".into(), 1);
    ctx.advance(400);
    ctx.shot("tiles-see-through");
    style.invoke_set_theme(1);
    ctx.advance(600);
    ctx.shot("tiles-see-through-light");
    style.invoke_set_wallpaper(8);
    ctx.advance(600);
    ctx.shot("tiles-see-through-light-dark-wallpaper");
    style.invoke_set_wallpaper(1);
    sys.invoke_pref("tiles_glass".into(), 0);
    ctx.advance(600);
    ctx.shot("tiles-light");
    style.invoke_set_theme(0);
    style.invoke_set_pure_black(true);
    ctx.advance(600);
    ctx.shot("tiles-pure-black");
    style.invoke_set_pure_black(false);
    style.invoke_set_scheme(5);
    ctx.advance(600);
    ctx.shot("tiles-amoled");
    style.invoke_set_scheme(0);
    sys.invoke_pref("tiles_more".into(), 1);
    ctx.advance(700);
    ctx.shot("tiles-six");
    sys.invoke_pref("tiles_more".into(), 0);
    ctx.advance(700);

    // held: edit mode; dragged over the next one: they change places
    let before: Vec<_> = tiles.get_items().iter().map(|t| (t.id, t.x, t.y)).collect();
    let place = |id: &str| tiles.get_items().row_data(find(id)).map(|t| (t.x, t.y)).unwrap();
    let ((px, py), (mx, my)) = (middle("phone"), middle("messages"));
    let (p0, m0) = (place("phone"), place("messages"));
    press(px, py);
    ctx.advance(700);
    assert!(shell.get_edit_mode(), "holding a tile does not start the edit mode");
    release(px, py);
    ctx.advance(500);
    ctx.shot("tiles-edit");
    assert_eq!(before, tiles.get_items().iter().map(|t| (t.id, t.x, t.y)).collect::<Vec<_>>());
    press(px, py);
    ctx.advance(700);
    for k in 1..=10 {
        to(px + (mx - px) * k as f32 / 10.0, py + (my - py) * k as f32 / 10.0 + 14.0);
        ctx.advance(16);
    }
    ctx.advance(400);
    ctx.shot("tiles-dragging");
    release(mx, my + 14.0);
    ctx.advance(600);
    assert_eq!((place("phone"), place("messages")), (m0, p0), "the two tiles did not change places");
    // the resize button of the tile just moved
    tiles.invoke_resize(find("phone") as i32);
    ctx.advance(600);
    ctx.shot("tiles-resized");
    tiles.invoke_unpin_at(find("tile:battery") as i32);
    ctx.advance(400);
    assert!(!tiles.get_items().iter().any(|t| t.id == "tile:battery"));
    // a tap where no tile is ends it (the last row of the page)
    shell.set_edit_mode(false);
    ctx.advance(500);
    let mine: Vec<_> = tiles.get_items().iter().map(|t| (t.id, t.size, t.x, t.y)).collect();
    // to the icons and back: nothing lost
    sys.invoke_pref("tiles".into(), 0);
    ctx.advance(600);
    ctx.shot("tiles-off-again");
    sys.invoke_pref("tiles".into(), 1);
    ctx.advance(600);
    let mut after: Vec<_> = tiles.get_items().iter().map(|t| (t.id, t.size, t.x, t.y)).collect();
    let mut mine = mine;
    mine.sort();
    after.sort();
    assert_eq!(mine, after, "the layout is not the one that was left");

    // Fingers as the phone reports them. A flick shorter than the 100 ms the
    // toolkit holds a press back, and a slow one: both scroll, none opens
    let finger = |phase: i_slint_core::input::TouchPhase, x: f32, y: f32| {
        let y = ctl_tiles::steady(ui, (phase != i_slint_core::input::TouchPhase::Started) as i32, 0, x, y);
        window.dispatch_event(WindowEvent::internal(i_slint_core::platform::InternalEvent::Touch {
            id: 0,
            position: i_slint_core::lengths::LogicalPoint::new(x, y),
            phase,
            event_time: None,
            history: Default::default(),
        }))
    };
    use i_slint_core::input::TouchPhase as P;
    let flick = |ctx: &Ctx, (x, y): (f32, f32), (dx, dy): (f32, f32), steps: u32| {
        finger(P::Started, x, y);
        for k in 1..=steps {
            ctx.advance(16);
            let f = k as f32 / steps as f32;
            finger(P::Moved, x + dx * f, y + dy * f);
        }
        finger(P::Ended, x + dx, y + dy);
    };
    // more tiles than fit, whatever the screen
    for a in ["notes", "clock", "calculator", "files", "camera", "photos", "maps", "store", "browser", "settings", "mail"] {
        tiles.invoke_pin(a.into());
    }
    for _ in 0..3 {
        for i in 0..tiles.get_items().row_count() {
            if tiles.get_items().row_data(i).unwrap().size != 3 { tiles.invoke_resize(i as i32); }
        }
    }
    ctx.advance(900);
    for steps in [2u32, 4, 12, 24] {
        let from = tiles.get_scrolled();
        flick(ctx, (w * 0.5, h * 0.7), (6.0, -h * 0.35), steps);
        ctx.advance(48);
        let end = tiles.get_scrolled();
        println!("TILES flick of {} ms: {from} to {end}", steps * 16);
        assert!(!shell.get_app_open(), "a flick of {} ms opens an app", steps * 16);
        assert!(end > from + 40.0, "a flick of {} ms does not scroll: {from} {end}", steps * 16);
        ctx.advance(2500);
        flick(ctx, (w * 0.5, h * 0.3), (-6.0, h * 0.6), 4);
        ctx.advance(2500);
        flick(ctx, (w * 0.5, h * 0.3), (-6.0, h * 0.6), 4);
        ctx.advance(2500);
        assert!(!shell.get_app_open());
    }
    // a finger that stops the page while it runs opens nothing
    flick(ctx, (w * 0.5, h * 0.8), (0.0, -h * 0.3), 3);
    ctx.advance(96);
    flick(ctx, (w * 0.5, h * 0.5), (0.0, 0.0), 3);
    ctx.advance(600);
    assert!(!shell.get_app_open(), "stopping the page opens an app");
    ctx.advance(1500);
    // sideways, quick and slow, there and back
    for steps in [3u32, 14] {
        flick(ctx, (w * 0.8, h * 0.5), (-w * 0.5, 8.0), steps);
        ctx.advance(900);
        assert!(tiles.get_list_open(), "a swipe of {} ms does not open the list", steps * 16);
        assert!(!shell.get_app_open());
        // the list scrolls and opens nothing
        flick(ctx, (w * 0.5, h * 0.8), (4.0, -h * 0.4), 4);
        ctx.advance(1500);
        assert!(!shell.get_app_open() && tiles.get_list_open() && !tiles.get_letters_open(), "a flick on the list of apps is a tap");
        // left at its top, where the steps further down expect it
        for _ in 0..3 {
            flick(ctx, (w * 0.5, h * 0.3), (0.0, h * 0.6), 4);
            ctx.advance(1500);
        }
        flick(ctx, (w * 0.3, h * 0.5), (w * 0.5, 8.0), steps);
        ctx.advance(900);
        assert!(!tiles.get_list_open(), "a swipe of {} ms does not close the list", steps * 16);
        assert!(!shell.get_app_open());
    }
    // a thumb draws no straight line: as far up or down as three fifths of the
    // way aside, quick and slow, there and back
    for (slant, steps) in [(0.3f32, 3u32), (-0.3, 9), (0.6, 4), (-0.6, 5), (0.6, 14), (-0.6, 20)] {
        flick(ctx, (w * 0.85, h * 0.5), (-w * 0.5, w * 0.5 * slant), steps);
        ctx.advance(900);
        assert!(tiles.get_list_open(), "a swipe of {} ms, slant {slant}, does not open the list", steps * 16);
        flick(ctx, (w * 0.25, h * 0.5), (w * 0.5, w * 0.5 * slant), steps);
        ctx.advance(900);
        assert!(!tiles.get_list_open(), "a swipe of {} ms, slant {slant}, does not close the list", steps * 16);
        assert!(!shell.get_app_open(), "a slanted swipe opens an app");
    }
    // more down than aside is scrolling still
    let from = tiles.get_scrolled();
    flick(ctx, (w * 0.4, h * 0.7), (w * 0.2, -h * 0.35), 8);
    ctx.advance(48);
    assert!(tiles.get_scrolled() > from + 40.0 && !tiles.get_list_open(), "a slanted flick does not scroll");
    ctx.advance(2500);
    // the list left part of the way down, the page too, at places that are no
    // round numbers: at rest a tap opens (the page once counted as moving for
    // good, and neither the tiles nor the list answered)
    flick(ctx, (w * 0.8, h * 0.5), (-w * 0.5, 8.0), 4);
    ctx.advance(900);
    assert!(tiles.get_list_open());
    flick(ctx, (w * 0.5, h * 0.8), (4.0, -h * 0.2713), 5);
    ctx.advance(2500);
    flick(ctx, (w * 0.3, h * 0.5), (w * 0.5, 8.0), 4);
    ctx.advance(900);
    assert!(!tiles.get_list_open());
    for part in [0.1137f32, 0.0719, 0.1371, -0.0933, 0.0577, -0.1213] {
        flick(ctx, (w * 0.5, h * 0.5), (3.0, -h * part), 11);
        ctx.advance(2500);
        // (one of the three may be the gap between two tiles, or a button)
        for y in [0.35, 0.5, 0.65] {
            flick(ctx, (24.0, h * y), (1.0, 1.0), 3);
            ctx.advance(900);
            if shell.get_app_open() { break; }
        }
        assert!(shell.get_app_open(), "part of the way down, at {}, a tap opens nothing", tiles.get_scrolled());
        shell.invoke_close_app();
        ctx.advance(900);
    }
    // the list back at its top, where the steps further down expect it
    flick(ctx, (w * 0.8, h * 0.5), (-w * 0.5, 8.0), 4);
    ctx.advance(900);
    for _ in 0..3 {
        flick(ctx, (w * 0.5, h * 0.3), (0.0, h * 0.6), 4);
        ctx.advance(1500);
    }
    flick(ctx, (w * 0.3, h * 0.5), (w * 0.5, 8.0), 4);
    ctx.advance(900);
    assert!(!tiles.get_list_open() && !shell.get_app_open());
    // and a tap still opens, away from the app's sign too: the corner of a tile
    for _ in 0..4 {
        flick(ctx, (w * 0.5, h * 0.3), (0.0, h * 0.6), 4);
        ctx.advance(1500);
    }
    flick(ctx, (16.0, 48.0), (2.0, 1.0), 3);
    assert!(shell.get_app_open(), "a tap in the corner of a tile opens nothing");
    // the tiles turn away, then the app turns in; and back
    assert!(tiles.get_turning(), "an app opens from its tile as from an icon");
    for ms in [130, 80, 110, 80] {
        frames(ctx, ms);
        ctx.shot("tiles-app-opening");
    }
    ctx.advance(700);
    ctx.shot("tiles-app-open");
    // (one picture at most: what waited for the end of the movement)
    let after = frames(ctx, 1000);
    assert!(after <= 1, "an open app draws while nothing changes: {after}");
    assert_eq!(frames(ctx, 1000), 0, "an open app goes on drawing");
    shell.invoke_close_app();
    for ms in [120, 130, 100] {
        frames(ctx, ms);
        ctx.shot("tiles-app-closing");
    }
    ctx.advance(900);
    ctx.shot("tiles-app-closed");
    // not from anywhere else, and never on the home of icons
    shell.invoke_open_app("notes".into(), 152.0, 300.0, 56.0);
    assert!(!tiles.get_turning(), "an app not opened from a tile turns");
    ctx.advance(900);
    assert!(tiles.get_turning(), "over the tiles it does not close their way");
    shell.invoke_close_app();
    ctx.advance(900);
    sys.invoke_pref("tiles".into(), 0);
    ctx.advance(600);
    shell.invoke_open_app("notes".into(), 152.0, 300.0, 56.0);
    ctx.advance(900);
    assert!(!tiles.get_turning(), "the home of icons turns");
    shell.invoke_close_app();
    ctx.advance(900);
    assert!(!tiles.get_turning());
    sys.invoke_pref("tiles".into(), 1);
    ctx.advance(600);

    // scrolled to the end: the arrow to the list
    for _ in 0..4 {
        press(w / 2.0, h * 0.8);
        for k in 1..=8 {
            to(w / 2.0, h * (0.8 - 0.07 * k as f32));
            ctx.advance(16);
        }
        release(w / 2.0, h * 0.24);
        ctx.advance(900);
    }
    ctx.shot("tiles-end");
    // swiped to the left: all apps
    press(w * 0.8, h * 0.5);
    for k in 1..=8 {
        to(w * (0.8 - 0.07 * k as f32), h * 0.5);
        ctx.advance(16);
    }
    ctx.shot("tiles-swiping");
    release(w * 0.24, h * 0.5);
    ctx.advance(700);
    assert!(tiles.get_list_open(), "the swipe does not open the list");
    ctx.shot("tiles-apps");
    // the first row is a letter: a tap shows them all
    press(40.0, 88.0 + 29.0);
    ctx.advance(150);
    release(40.0, 88.0 + 29.0);
    ctx.advance(400);
    assert!(tiles.get_letters_open());
    ctx.shot("tiles-letters");
    ui.invoke_hw_back();
    assert!(!tiles.get_letters_open() && tiles.get_list_open(), "Back closes one thing at a time");
    ctx.advance(300);
    // to the letter M, and Music held: it came from the Store, it can go
    tiles.set_letters_open(true);
    ctx.advance(300);
    let n = if w > h { 9 } else { 5 };
    let lines = tiles.get_letters().row_count().div_ceil(n) as f32;
    let side = 64f32.min(((w - 40.0) / n as f32).min((h - 60.0) / lines));
    let i = tiles.get_letters().iter().position(|l| l.l == "M").unwrap();
    let (x, y) = (
        (w - n as f32 * side) / 2.0 + ((i % n) as f32 + 0.5) * side,
        40.0 + ((h - 40.0 - lines * side) / 2.0).max(0.0) + ((i / n) as f32 + 0.5) * side,
    );
    press(x, y);
    ctx.advance(120);
    release(x, y);
    ctx.advance(400);
    assert!(!tiles.get_letters_open(), "the letter does nothing");
    ctx.shot("tiles-apps-m");
    let row = tiles.get_letters().row_data(i).unwrap().row as usize;
    let music = tiles.get_list().iter().position(|a| a.app.id == "music").unwrap();
    let y = 88.0 + (music - row) as f32 * 58.0 + 29.0;
    if y < h - 40.0 {
        press(120.0, y);
        ctx.advance(800);
        release(120.0, y);
        ctx.advance(700);
        assert!(tiles.get_menu_open());
        ctx.shot("tiles-app-menu-store");
        // Uninstall asks first
        press(120.0, h - 56.0);
        ctx.advance(120);
        release(120.0, h - 56.0);
        ctx.advance(400);
        ctx.shot("tiles-uninstall");
        ui.invoke_hw_back();
        ctx.advance(500);
    }
    // back up
    for _ in 0..4 {
        press(w * 0.5, h * 0.35);
        for k in 1..=8 {
            to(w * 0.5, h * (0.35 + 0.07 * k as f32));
            ctx.advance(16);
        }
        release(w * 0.5, h * 0.91);
        ctx.advance(900);
    }
    press(120.0, 88.0 + 58.0 + 29.0);
    ctx.advance(800);
    release(120.0, 88.0 + 58.0 + 29.0);
    ctx.advance(700);
    assert!(tiles.get_menu_open());
    ctx.shot("tiles-app-menu");
    ui.invoke_hw_back();
    ctx.advance(500);
    let n = tiles.get_items().row_count();
    tiles.invoke_pin("tile:battery".into());
    ctx.advance(300);
    assert_eq!(tiles.get_items().row_count(), n + 1);
    // swiped to the right: the tiles again
    press(w * 0.3, h * 0.5);
    for k in 1..=8 {
        to(w * (0.3 + 0.07 * k as f32), h * 0.5);
        ctx.advance(16);
    }
    release(w * 0.86, h * 0.5);
    ctx.advance(3500);
    assert!(!tiles.get_list_open(), "the swipe does not close the list");
    ctx.shot("tiles-end-pinned");

    shell.invoke_open_app("settings".into(), 152.0, 300.0, 56.0);
    ctx.advance(900);
    sys.invoke_pref("tiles_glass".into(), 1);
    ui.global::<Settings>().invoke_open_page("style".into());
    ctx.advance(700);
    ctx.shot("tiles-settings");
    for _ in 0..if w > h { 2 } else { 1 } {
        press(w * 0.8, h * 0.8);
        for k in 1..=10 {
            to(w * 0.8, h * (0.8 - 0.05 * k as f32));
            ctx.advance(16);
        }
        // held still: the page does not run on
        for _ in 0..20 {
            to(w * 0.8, h * 0.3);
            ctx.advance(16);
        }
        release(w * 0.8, h * 0.3);
        ctx.advance(600);
    }
    ctx.shot("tiles-settings-more");
}
