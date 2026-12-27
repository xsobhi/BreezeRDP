use super::*;
use crate::trust::Doubt;
use iroh_base::SecretKey;
use egui::{Color32 as Color, Theme};
use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};

#[test]
fn invitation_and_viewer_arguments() {
    let pin = "ab".repeat(32);
    let mut target = Target {
        host: format!("breezerdp connect 127.0.0.1 --port 4488 --pin {pin}"),
        choices: Choices {
            reconnect: true,
            profile: Profile::Slow,
            start: Start::Large,
            ..Default::default()
        },
        ..Default::default()
    };
    target.import().unwrap();
    assert_eq!(target.pin, pin);
    assert_eq!((&*target.user, &*target.host), ("breeze", "127.0.0.1:4488"));
    target.user = r"WORK\alex".into();
    let args = target.arguments().unwrap();
    assert_eq!(
        args,
        [
            "connect",
            "127.0.0.1",
            "--port=4488",
            "--user=alex",
            "--profile=slow",
            "--password-stdin",
            "--domain=WORK",
            &format!("--pin={pin}"),
            "--reconnect"
        ]
    );
    target.choices.apart = true;
    let args = target.arguments().unwrap();
    assert_eq!(args.last().unwrap(), "--no-clipboard");
    target.choices.mute = true;
    let args = target.arguments().unwrap();
    assert_eq!(args.last().unwrap(), "--no-sound");
    target.host.push_str(" --control");
    assert!(target.import().is_err());
    assert!(target.arguments().is_err());
    for addr in ["0.0.0.0", "203.0.113.1", "--help", "$(test)"] {
        target.host = format!("breezerdp connect {addr} --port 3390 --pin {pin}");
        assert!(target.import().is_err());
    }
}

#[test]
fn port_and_user_follow_the_kind() {
    let mut target = Target {
        host: "pc.example".into(),
        ..Default::default()
    };
    let port = |target: &Target| target.place().unwrap().1;
    assert_eq!((port(&target), &*target.user), (3389, ""));
    target.set_shared(true);
    assert_eq!((port(&target), &*target.user), (3390, "breeze"));
    target.set_shared(false);
    assert_eq!((port(&target), &*target.user), (3389, ""));
    // What a person typed stays.
    target.host = "pc.example:4000".into();
    target.user = "alex".into();
    target.set_shared(true);
    assert_eq!((port(&target), &*target.user), (4000, "alex"));
}

#[test]
fn a_port_stands_behind_the_name() {
    for (text, host, number) in [
        (" pc.example ", "pc.example", 3389),
        ("10.0.0.5:3390", "10.0.0.5", 3390),
        ("fd00::5", "fd00::5", 3389),
        ("[fd00::5]:3390", "fd00::5", 3390),
    ] {
        assert_eq!(place(text, COMPUTER_PORT).unwrap(), (host.into(), number));
        assert_eq!(typed(host, number, COMPUTER_PORT), text.trim());
    }
    for text in ["pc:", "pc:0", "pc:70000", "pc:rdp", "[fd00::5"] {
        assert!(place(text, COMPUTER_PORT).is_err(), "{text}");
    }
}

#[test]
fn saved_computers_survive_odd_names() {
    let choices = Choices {
        profile: Profile::Slow,
        apart: true,
        mute: true,
        pictures: Some(false),
        all: true,
        fixed: true,
        reconnect: true,
        saver: true,
        start: Start::Size(1280, 800),
        monitor: Some(2),
        keys: KeysGo::Never,
        udp: true,
    };
    let mut saved = Computer {
        name: "Desk\tat\nwork".into(),
        host: "desk.example".into(),
        port: 3389,
        user: r"WORK\alex".into(),
        choices,
    };
    let line = saved.line();
    assert_eq!(line.lines().count(), 1);
    saved.name = "Desk at work".into();
    assert_eq!(Computer::parse(line.trim_end_matches('\n')).unwrap(), saved);
    saved.choices.start = Start::Full;
    assert_eq!(Computer::parse(saved.line().trim_end()).unwrap(), saved);
    // As version 0.4.0 wrote it: the clipboard is shared.
    let old = Computer::parse("desk\thost\t3389\tuser\tBalanced").unwrap();
    let before = Choices {
        start: Start::Large,
        ..Default::default()
    };
    assert_eq!(old.choices, before);
    assert_eq!(Computer::parse(old.line().trim_end()).unwrap(), old);
    assert!(Computer::parse("desk\thost\tport\tuser\tSlow").is_none());
}

#[test]
fn a_size_from_a_larger_monitor_still_has_its_place() {
    let all = tabs::sizes((1366, 768));
    assert_eq!(all[0], Start::Size(800, 600));
    assert_eq!(all[all.len() - 2..], [Start::Large, Start::Full]);
    assert_eq!(
        all[tabs::step(&all, Start::Size(3840, 2160))],
        all[all.len() - 3]
    );
    assert_eq!(all[tabs::step(&all, Start::Full)], Start::Full);
}

#[test]
fn old_files_load_and_a_damaged_one_is_kept() {
    let folder = std::env::temp_dir().join(format!("breezerdp-{:x}", rand::random::<u64>()));
    let path = folder.join("computers.txt");
    assert_eq!(load(&path).unwrap(), (Vec::new(), None));
    // As 0.7.2 wrote it, and before it 0.4.0.
    let old = "desk\tdesk.example\t3389\tWORK\\alex\tSlow\tno clipboard\tsound\tpictures\tall monitors\n\
               lab\t10.0.0.5\t3390\tsam\tNative\n";
    trust::write(&path, old).unwrap();
    let (list, aside) = load(&path).unwrap();
    assert!(aside.is_none() && std::fs::read_to_string(&path).unwrap() == old);
    assert_eq!((list.len(), list[0].user.as_str()), (2, "WORK\\alex"));
    let first = &list[0].choices;
    assert!(first.apart && first.all && first.pictures == Some(true));
    assert_eq!((first.start, first.profile), (Start::Large, Profile::Slow));
    // Each of these must stay on the disk as it was.
    let half = [old.as_bytes(), b"new\tpc.example\t33"].concat();
    let bytes = [old.as_bytes(), b"caf\xe9\tpc\t3389\tsam\tSlow\n"].concat();
    let wide: Vec<u8> = old.encode_utf16().flat_map(u16::to_le_bytes).collect();
    for (n, (broken, good)) in [(half, 2), (bytes, 3), (wide, 0)].into_iter().enumerate() {
        trust::write(&path, &broken).unwrap();
        let (list, aside) = load(&path).unwrap();
        assert_eq!(list.len(), good);
        let aside = aside.unwrap();
        assert!(aside.ends_with(format!("computers.damaged-{}.txt", n + 1)));
        assert_eq!(std::fs::read(&aside).unwrap(), broken);
        assert_eq!(load(&path).unwrap(), (list, None));
    }
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_paired_computer_replaces_nothing() {
    let mut list = vec![Computer::parse("Desk\tdesk.example\t3389\tuser\tSlow").unwrap()];
    for (host, name) in [("a.link", "Desk"), ("b.link", "Desk"), ("a.link", "Other")] {
        paired(&mut list, host, name);
    }
    let list: Vec<_> = list.iter().map(|c| (&*c.name, &*c.host)).collect();
    let wanted = [
        ("Desk", "desk.example"),
        ("Desk 2", "a.link"),
        ("Desk 3", "b.link"),
    ];
    assert_eq!(list, wanted);
}

#[test]
fn a_pairing_link_is_only_a_question() {
    let mut app = Desktop::default();
    assert!(!app.offer("desk.example"));
    assert!(app.offer("breezerdp://link/AAAA"));
    assert!(app.offered.is_none() && !app.error.is_empty());
    assert!(app.offer(&crate::link::tests::link("Studio").text()));
    assert!(app.offered.is_some() && app.adding.is_none() && app.error.is_empty());
}

fn views() -> Vec<(String, Desktop)> {
    let question = |doubt| Question {
        address: "desk.example:3389".into(),
        seen: trust::Seen {
            certificate: auth::Certificate {
                pin: [0xa7; 32],
                name: "CN=desk.example".into(),
                issuer: "CN=desk.example".into(),
                from: "2026-01-01".into(),
                until: "2036-01-01".into(),
            },
            system: false,
            nla: false,
        },
        downgrade: doubt != Doubt::First,
        damaged: false,
        doubt,
    };
    let computer = |name: &str, host: &str, port| Computer {
        name: name.into(),
        host: host.into(),
        port,
        user: "alex".into(),
        choices: Choices::default(),
    };
    let page = |page| {
        let mut app = Desktop {
            page,
            focus: false,
            computers: vec![
                computer("Office", "desk.example", 3389),
                computer("Lab", "10.0.0.5", 3390),
            ],
            ..Default::default()
        };
        app.choose(app.computers[0].clone());
        app
    };
    let mut views = vec![("closed".to_string(), page(Page::Main))];
    for tab in [
        Tab::General,
        Tab::Display,
        Tab::Local,
        Tab::Experience,
        Tab::Advanced,
    ] {
        let mut app = page(Page::Main);
        (app.options, app.tab) = (true, tab);
        views.push((format!("{tab:?}").to_lowercase(), app));
    }
    for other in [Page::Password, Page::Saved, Page::Share, Page::Help] {
        views.push((format!("{other:?}").to_lowercase(), page(other)));
    }
    let mut shared = page(Page::Main);
    (shared.options, shared.tab) = (true, Tab::Advanced);
    shared.target.set_shared(true);
    views.push(("shared".into(), shared));
    for (name, doubt) in [
        ("first", Doubt::First),
        ("changed", Doubt::Changed([0x3c; 32])),
    ] {
        let mut app = page(Page::Main);
        app.question = Some(question(doubt));
        views.push((name.into(), app));
    }
    let mut add = page(Page::Main);
    add.offered = Some(crate::link::tests::link("Studio"));
    views.push(("add".into(), add));
    let mut far = page(Page::Main);
    let host = SecretKey::from_bytes(&[1; 32]).public().to_z32() + ".link";
    paired(&mut far.computers, &host, "Studio");
    let studio = far.computers.iter().find(|c| c.host == host).unwrap();
    far.choose(studio.clone());
    views.push(("far".into(), far));
    let mut waiting = page(Page::Main);
    waiting.info = "Checking the computer…".into();
    waiting.check = Some(mpsc::channel().1);
    waiting.check_since = Instant::now().checked_sub(Duration::from_secs(5)).unwrap();
    views.push(("waiting".into(), waiting));
    let mut failed = page(Page::Main);
    failed.error = "The computer did not accept the user name or the password.".into();
    views.push(("failed".into(), failed));
    views
}

/// BREEZE_TEST_PREVIEWS: a folder for the pictures.
#[test]
fn render_forms_without_gpu() {
    for (theme, scale) in [
        (Theme::Light, 1.),
        (Theme::Dark, 1.),
        (Theme::Light, 1.25),
        (Theme::Dark, 1.5),
        (Theme::Light, 2.),
    ] {
        for (name, mut app) in views() {
            // Only a sender that is alive means "no answer yet".
            let (_answer, check) = mpsc::channel();
            if app.check.is_some() {
                app.check = Some(check);
            }
            let ctx = egui::Context::default();
            look::style(&ctx);
            ctx.set_theme(theme);
            ctx.set_pixels_per_point(scale);
            let mut renderer = EguiSoftwareRender::new(ColorFieldOrder::Rgba);
            let (mut pixels, mut size) = (Vec::new(), (0, 0));
            for _ in 0..4 {
                let height = if app.height == 0. { 270. } else { app.height };
                let points = vec2(window::WIDTH, height);
                size = (
                    (points.x * scale) as usize,
                    (points.y * scale).ceil() as usize,
                );
                pixels = vec![[0u8; 4]; size.0 * size.1];
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, points)),
                    ..Default::default()
                };
                let out = ctx.run_ui(input, |ui| app.draw(ui));
                let primitives = ctx.tessellate(out.shapes, out.pixels_per_point);
                renderer.render(
                    &mut BufferMutRef::new(&mut pixels, size.0, size.1),
                    &primitives,
                    &out.textures_delta,
                    out.pixels_per_point,
                );
            }
            if let Some(dir) = std::env::var_os("BREEZE_TEST_PREVIEWS") {
                let mode = if theme == Theme::Dark {
                    "dark"
                } else {
                    "light"
                };
                let file = format!("{name}-{mode}-{}.png", scale * 100.);
                let (w, h) = (size.0 as u32, size.1 as u32);
                let kind = xcap::image::ColorType::Rgba8;
                let path = std::path::PathBuf::from(dir).join(file);
                xcap::image::save_buffer(path, pixels.as_flattened(), w, h, kind).unwrap();
            }
            // The whole main button is in sight, in the lower part of the window.
            if app.check.is_none() {
                let accent: Color = ctx.style_of(theme).visuals.selection.bg_fill;
                let foot = &pixels[size.0 * (size.1 - (64. * scale) as usize)..];
                let found = foot.iter().filter(|p| **p == accent.to_array()).count() as f32;
                assert!(found > 1700. * scale * scale, "{name} {scale}: {found}");
            }
        }
    }
}

#[test]
fn a_slow_click_counts() {
    let ctx = egui::Context::default();
    look::style(&ctx);
    let at = egui::pos2(20., 20.);
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    let mut clicked = false;
    for (time, event) in [
        (1., egui::Event::PointerMoved(at)),
        (1.1, button(true)),
        (4., button(false)),
    ] {
        let input = egui::RawInput {
            time: Some(time),
            events: vec![event],
            ..Default::default()
        };
        let _ = ctx.run_ui(input, |ui| {
            let area = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(80., 40.));
            clicked |= ui.put(area, egui::Button::new("Forget")).clicked();
        });
    }
    assert!(clicked);
}

#[test]
fn letters_on_any_accent_colour_can_be_read() {
    let light = |c: Color| {
        let c = egui::Rgba::from(c);
        0.2126 * c.r() + 0.7152 * c.g() + 0.0722 * c.b() + 0.05
    };
    for rgb in 0..1000u32 {
        let part = |n: u32| (n % 10 * 28) as u8;
        let fill = Color::from_rgb(part(rgb), part(rgb / 10), part(rgb / 100));
        let (a, b) = (light(fill), light(look::on(fill)));
        assert!(a.max(b) / a.min(b) >= 4.5, "{fill:?}");
    }
}

#[test]
fn enter_in_a_text_box_connects() {
    let ctx = egui::Context::default();
    look::style(&ctx);
    let mut app = Desktop::default();
    app.target.host = "desk.example".into();
    let mut draw = |events: Vec<egui::Event>| {
        let area = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(window::WIDTH, 300.));
        let input = egui::RawInput {
            screen_rect: Some(area),
            events,
            ..Default::default()
        };
        let _ = ctx.run_ui(input, |ui| app.draw(ui));
        app.page
    };
    let enter = |pressed| egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Default::default(),
    };
    // The computer has the keyboard. Without a password it is asked for.
    draw(vec![]);
    assert_eq!(draw(vec![]), Page::Main);
    assert_eq!(draw(vec![enter(true)]), Page::Password);
    // The same Enter must not press "OK" there as well.
    assert_eq!(draw(vec![enter(false)]), Page::Password);
}
