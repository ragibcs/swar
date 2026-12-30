use crate::ipc;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;
use swar_core::i18n;
use swar_core::{ClientRequest, Config, DaemonResponse, Language, OutputMode, SwarPaths};
use swar_platform::{HYPRLAND_LUA_SNIPPET, HyprlandPlatform, Platform};

/// 5-step First Run onboarding wizard per `docs/PLAN.md`:
/// 1. Choose languages and download models
/// 2. Test microphone
/// 3. Copy Hyprland keybinding (Swar never edits Hyprland config)
/// 4. Dictate into a test box
/// 5. Choose output mode and finish
pub fn open_first_run_window(app: &gtk4::Application, paths: SwarPaths, initial_cfg: Config) {
    let s = i18n::strings(initial_cfg.ui_locale);
    let window = gtk4::ApplicationWindow::builder()
        .application(app)
        .title(s.first_run_title)
        .default_width(580)
        .default_height(420)
        .build();

    let cfg_state = Rc::new(RefCell::new(initial_cfg));
    let step_idx = Rc::new(RefCell::new(0usize));

    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    root.set_margin_top(16);
    root.set_margin_bottom(16);
    root.set_margin_start(16);
    root.set_margin_end(16);

    let stack = gtk4::Stack::new();
    stack.set_vexpand(true);

    // Step 1: Models
    let s1 = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
    s1.append(&heading("1. Choose languages & download offline models"));
    let bn_chk = gtk4::CheckButton::with_label("Bangla (বাংলা, ~34.2 MiB, Apache-2.0)");
    bn_chk.set_active(true);
    let en_chk = gtk4::CheckButton::with_label("English (~31.9 MiB, Apache-2.0)");
    en_chk.set_active(true);
    let dl_status = gtk4::Label::new(Some("Models are verified by SHA-256 and unpacked locally."));
    dl_status.set_xalign(0.0);
    dl_status.set_wrap(true);
    let dl_btn = gtk4::Button::with_label("Install selected models");
    dl_btn.add_css_class("swar-btn-primary");
    {
        let p = paths.clone();
        let bn_c = bn_chk.clone();
        let en_c = en_chk.clone();
        let st_lbl = dl_status.clone();
        dl_btn.connect_clicked(move |button| {
            let lang = match (bn_c.is_active(), en_c.is_active()) {
                (true, true) => None,
                (true, false) => Some(Language::Bn),
                (false, true) => Some(Language::En),
                (false, false) => {
                    st_lbl.set_text("Select at least one language.");
                    return;
                }
            };
            st_lbl.set_text(
                "Installing models via daemon (or run `swar model install` in terminal)…",
            );
            button.set_sensitive(false);
            let button = button.clone();
            let st_lbl = st_lbl.clone();
            ipc::send_request_on_main(
                p.clone(),
                ClientRequest::InstallModel { language: lang },
                move |result| {
                    button.set_sensitive(true);
                    match result {
                        Ok(DaemonResponse::Ok { .. }) => st_lbl.set_text(
                            "Model download started. Verify completion with `swar model list`.",
                        ),
                        Ok(DaemonResponse::Error { message, .. }) => st_lbl.set_text(&message),
                        Ok(_) => st_lbl.set_text("Unexpected model response."),
                        Err(err) => st_lbl.set_text(&format!("Model install failed: {err}")),
                    }
                },
            );
        });
    }
    s1.append(&bn_chk);
    s1.append(&en_chk);
    s1.append(&dl_btn);
    s1.append(&dl_status);
    stack.add_named(&s1, Some("step0"));

    // Step 2: Mic check
    let s2 = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
    s2.append(&heading("2. Check your microphone"));
    let mic_note = gtk4::Label::new(Some(
        "Run `swar doctor` in a terminal to verify PipeWire/ALSA input devices, wl-copy, wtype, and Hyprland.",
    ));
    mic_note.set_xalign(0.0);
    mic_note.set_wrap(true);
    s2.append(&mic_note);
    stack.add_named(&s2, Some("step1"));

    // Step 3: Keybindings
    let s3 = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
    s3.append(&heading("3. Add a Hyprland keybinding"));
    let snippet = HYPRLAND_LUA_SNIPPET;
    let sn_lbl = gtk4::Label::new(Some(snippet));
    sn_lbl.set_xalign(0.0);
    sn_lbl.set_selectable(true);
    sn_lbl.add_css_class("swar-snippet");
    let copy_sn = gtk4::Button::with_label(s.btn_copy_snippet);
    copy_sn.add_css_class("swar-btn");
    {
        let text = snippet.to_string();
        copy_sn.connect_clicked(move |_| {
            let text = text.clone();
            std::thread::spawn(move || {
                let _ = HyprlandPlatform::new().copy_to_clipboard(&text);
            });
        });
    }
    s3.append(&sn_lbl);
    s3.append(&copy_sn);
    stack.add_named(&s3, Some("step2"));

    // Step 4: Test box
    let s4 = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
    s4.append(&heading("4. Try dictating into this box"));
    let test_view = gtk4::TextView::new();
    test_view.set_wrap_mode(gtk4::WrapMode::WordChar);
    test_view.set_vexpand(true);
    test_view.add_css_class("swar-transcript");
    let test_scroll = gtk4::ScrolledWindow::builder()
        .vexpand(true)
        .child(&test_view)
        .build();
    s4.append(&test_scroll);
    stack.add_named(&s4, Some("step3"));

    // Step 5: Output mode
    let s5 = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
    s5.append(&heading("5. Choose how Swar delivers text"));
    let dd = gtk4::DropDown::from_strings(&[
        "Insert into focused window (Ctrl+V)",
        "Copy to clipboard only",
        "Always open Review window",
    ]);
    {
        let st = Rc::clone(&cfg_state);
        dd.connect_selected_notify(move |d| {
            st.borrow_mut().output_mode = match d.selected() {
                0 => OutputMode::Insert,
                1 => OutputMode::Copy,
                _ => OutputMode::Review,
            };
        });
    }
    s5.append(&dd);
    let priv_note = gtk4::Label::new(Some(s.clipboard_warning));
    priv_note.set_xalign(0.0);
    priv_note.set_wrap(true);
    priv_note.add_css_class("swar-muted");
    s5.append(&priv_note);
    stack.add_named(&s5, Some("step4"));

    let nav = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    nav.set_halign(gtk4::Align::End);
    let back_btn = gtk4::Button::with_label("Back");
    back_btn.add_css_class("swar-btn");
    back_btn.set_sensitive(false);
    let next_btn = gtk4::Button::with_label("Next");
    next_btn.add_css_class("swar-btn-primary");

    {
        let st = Rc::clone(&step_idx);
        let stack_c = stack.clone();
        let next_c = next_btn.clone();
        let back_c = back_btn.clone();
        back_btn.connect_clicked(move |_| {
            let mut idx = st.borrow_mut();
            if *idx > 0 {
                *idx -= 1;
                stack_c.set_visible_child_name(&format!("step{}", *idx));
                back_c.set_sensitive(*idx > 0);
                next_c.set_label("Next");
            }
        });
    }
    {
        let st = Rc::clone(&step_idx);
        let cfg_c = Rc::clone(&cfg_state);
        let stack_c = stack.clone();
        let back_c = back_btn.clone();
        let win = window.clone();
        let p = paths.clone();
        next_btn.connect_clicked(move |btn| {
            let mut idx = st.borrow_mut();
            if *idx < 4 {
                *idx += 1;
                stack_c.set_visible_child_name(&format!("step{}", *idx));
                back_c.set_sensitive(true);
                if *idx == 4 {
                    btn.set_label("Finish");
                }
            } else {
                let mut cfg = cfg_c.borrow().clone();
                cfg.first_run_completed = true;
                btn.set_sensitive(false);
                let btn = btn.clone();
                let win = win.clone();
                ipc::send_request_on_main(
                    p.clone(),
                    ClientRequest::UpdateConfig { config: cfg },
                    move |result| {
                        btn.set_sensitive(true);
                        match result {
                            Ok(DaemonResponse::Ok { .. }) => win.close(),
                            Ok(DaemonResponse::Error { message, .. }) => {
                                btn.set_tooltip_text(Some(&message))
                            }
                            Ok(_) => btn.set_tooltip_text(Some("Unexpected save response.")),
                            Err(err) => btn
                                .set_tooltip_text(Some(&format!("Could not save settings: {err}"))),
                        }
                    },
                );
            }
        });
    }

    nav.append(&back_btn);
    nav.append(&next_btn);

    root.append(&stack);
    root.append(&nav);
    window.set_child(Some(&root));
    window.present();
}

fn heading(text: &str) -> gtk4::Label {
    let l = gtk4::Label::new(Some(text));
    l.set_xalign(0.0);
    l.add_css_class("swar-label");
    l
}
