use crate::ipc;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;
use swar_core::i18n;
use swar_core::{
    ClientRequest, Config, DaemonResponse, Language, OutputMode, PerformanceProfile, SwarPaths,
    UiLocale,
};
use swar_platform::{HYPRLAND_LEGACY_SNIPPET, HYPRLAND_LUA_SNIPPET, HyprlandPlatform, Platform};

pub fn open_settings_window(app: &gtk4::Application, paths: SwarPaths, initial_cfg: Config) {
    let s = i18n::strings(initial_cfg.ui_locale);
    let window = gtk4::ApplicationWindow::builder()
        .application(app)
        .title(s.settings_title)
        .default_width(640)
        .default_height(480)
        .build();

    let cfg_state = Rc::new(RefCell::new(initial_cfg.clone()));

    let split = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    let stack = gtk4::Stack::new();
    stack.set_hexpand(true);
    stack.set_vexpand(true);

    let sidebar = gtk4::StackSidebar::new();
    sidebar.set_stack(&stack);
    sidebar.set_size_request(160, -1);

    // 1. General
    let general = page_box();
    let lang_row = labelled_dropdown(
        "Default dictation language",
        &["বাংলা (bn)", "English (en)"],
        match initial_cfg.default_language {
            Language::Bn => 0,
            Language::En => 1,
        },
        {
            let st = Rc::clone(&cfg_state);
            move |idx| {
                st.borrow_mut().default_language =
                    if idx == 0 { Language::Bn } else { Language::En };
            }
        },
    );
    let ui_locale_row = labelled_dropdown(
        "Interface language",
        &["English", "বাংলা"],
        match initial_cfg.ui_locale {
            UiLocale::En => 0,
            UiLocale::Bn => 1,
        },
        {
            let st = Rc::clone(&cfg_state);
            move |idx| {
                st.borrow_mut().ui_locale = if idx == 0 { UiLocale::En } else { UiLocale::Bn };
            }
        },
    );
    let output_row = labelled_dropdown(
        "Output mode",
        &["Review", "Copy", "Insert"],
        match initial_cfg.output_mode {
            OutputMode::Review => 0,
            OutputMode::Copy => 1,
            OutputMode::Insert => 2,
        },
        {
            let st = Rc::clone(&cfg_state);
            move |idx| {
                st.borrow_mut().output_mode = match idx {
                    0 => OutputMode::Review,
                    1 => OutputMode::Copy,
                    _ => OutputMode::Insert,
                };
            }
        },
    );
    let terminal_row = labelled_switch(
        "Allow Ctrl+Shift+V paste in terminals (opt-in)",
        initial_cfg.terminal_paste_opt_in,
        {
            let st = Rc::clone(&cfg_state);
            move |v| st.borrow_mut().terminal_paste_opt_in = v
        },
    );
    let autostart_row = labelled_switch(
        "Start daemon at login (systemd user unit)",
        initial_cfg.autostart,
        {
            let st = Rc::clone(&cfg_state);
            move |v| st.borrow_mut().autostart = v
        },
    );
    general.append(&lang_row);
    general.append(&ui_locale_row);
    general.append(&output_row);
    general.append(&terminal_row);
    general.append(&autostart_row);
    stack.add_titled(&general, Some("general"), s.nav_general);

    // 2. Audio
    let audio = page_box();
    let mic_entry = gtk4::Entry::new();
    mic_entry.set_placeholder_text(Some("Default PipeWire/ALSA input"));
    if let Some(ref mic) = initial_cfg.microphone {
        mic_entry.set_text(mic);
    }
    {
        let st = Rc::clone(&cfg_state);
        mic_entry.connect_changed(move |e| {
            let txt = e.text().to_string();
            st.borrow_mut().microphone = if txt.trim().is_empty() {
                None
            } else {
                Some(txt)
            };
        });
    }
    audio.append(&section_label(
        "Microphone device name (leave empty for system default)",
    ));
    audio.append(&mic_entry);
    let audio_hint = gtk4::Label::new(Some(
        "Swar opens the microphone only while recording and closes it immediately when stopped. If unplugged, Swar stops and never silently switches devices.",
    ));
    audio_hint.set_wrap(true);
    audio_hint.set_xalign(0.0);
    audio_hint.add_css_class("swar-muted");
    audio.append(&audio_hint);
    stack.add_titled(&audio, Some("audio"), s.nav_audio);

    // 3. Models
    let models_page = page_box();
    let offline_row = labelled_switch(
        "Offline mode (blocks all model downloads)",
        initial_cfg.offline_mode,
        {
            let st = Rc::clone(&cfg_state);
            move |v| st.borrow_mut().offline_mode = v
        },
    );
    models_page.append(&offline_row);

    let models_info = gtk4::Label::new(Some("Loading model status…"));
    models_info.set_wrap(true);
    models_info.set_xalign(0.0);
    models_page.append(&models_info);
    {
        let page = models_page.clone();
        let info = models_info.clone();
        let p = paths.clone();
        ipc::send_request_on_main(paths.clone(), ClientRequest::ListModels, move |result| {
            let models = match result {
                Ok(DaemonResponse::Models { models }) => models,
                Ok(DaemonResponse::Error { message, .. }) => {
                    info.set_text(&message);
                    return;
                }
                Ok(_) => {
                    info.set_text("Unexpected model status response.");
                    return;
                }
                Err(err) => {
                    info.set_text(&format!("Model status unavailable: {err}"));
                    return;
                }
            };
            info.set_text("Bangla and English are separate offline models.");
            for m in models {
                let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
                let mb = m.size_bytes as f64 / (1024.0 * 1024.0);
                let status_txt = if m.installed {
                    "Installed"
                } else {
                    "Not installed"
                };
                let lbl = gtk4::Label::new(Some(&format!(
                    "{} ({:.1} MiB) — {} [{}]",
                    m.filename, mb, status_txt, m.license
                )));
                lbl.set_xalign(0.0);
                lbl.set_hexpand(true);
                lbl.set_wrap(true);
                row.append(&lbl);

                if let Some(lang) = m.language {
                    let btn = gtk4::Button::with_label(if m.installed {
                        s.btn_remove
                    } else {
                        s.btn_install
                    });
                    btn.add_css_class("swar-btn");
                    let p = p.clone();
                    let installed = m.installed;
                    let info = info.clone();
                    btn.connect_clicked(move |button| {
                        let req = if installed {
                            ClientRequest::RemoveModel { language: lang }
                        } else {
                            ClientRequest::InstallModel {
                                language: Some(lang),
                            }
                        };
                        button.set_sensitive(false);
                        info.set_text(if installed {
                            "Removing model…"
                        } else {
                            "Installing model…"
                        });
                        let button = button.clone();
                        let info = info.clone();
                        ipc::send_request_on_main(p.clone(), req, move |result| {
                            button.set_sensitive(true);
                            match result {
                                Ok(DaemonResponse::Ok { .. }) => {
                                    info.set_text(if installed {
                                        "Model removed. Reopen Settings to refresh the list."
                                    } else {
                                        "Model download started. Reopen Settings later to check verification."
                                    });
                                }
                                Ok(DaemonResponse::Error { message, .. }) => {
                                    info.set_text(&message)
                                }
                                Ok(_) => info.set_text("Unexpected model response."),
                                Err(err) => {
                                    info.set_text(&format!("Model operation failed: {err}"))
                                }
                            }
                        });
                    });
                    row.append(&btn);
                }
                page.append(&row);
            }
        });
    }
    stack.add_titled(&models_page, Some("models"), s.nav_models);

    // 4. Shortcuts
    let shortcuts = page_box();
    let ver_lbl = gtk4::Label::new(Some(
        "Hyprland 0.55+ uses Lua bindings. Swar never edits your Hyprland config automatically.",
    ));
    ver_lbl.set_xalign(0.0);
    ver_lbl.set_wrap(true);
    shortcuts.append(&ver_lbl);

    shortcuts.append(&snippet_block(HYPRLAND_LUA_SNIPPET, s.btn_copy_snippet));
    shortcuts.append(&snippet_block(HYPRLAND_LEGACY_SNIPPET, s.btn_copy_snippet));
    stack.add_titled(&shortcuts, Some("shortcuts"), s.nav_shortcuts);

    // 5. Text
    let text_page = page_box();
    let bn_digits_row = labelled_switch(
        "Convert digits to Bangla numerals (০-৯) in Bangla mode",
        initial_cfg.bangla_digits,
        {
            let st = Rc::clone(&cfg_state);
            move |v| st.borrow_mut().bangla_digits = v
        },
    );
    text_page.append(&bn_digits_row);
    text_page.append(&section_label(
        "Custom dictionary / hotwords (one phrase per line)",
    ));
    let dict_buf = gtk4::TextBuffer::new(None);
    dict_buf.set_text(&initial_cfg.custom_dictionary.join("\n"));
    let dict_view = gtk4::TextView::with_buffer(&dict_buf);
    dict_view.set_vexpand(true);
    {
        let st = Rc::clone(&cfg_state);
        dict_buf.connect_changed(move |b| {
            let txt = b.text(&b.start_iter(), &b.end_iter(), false);
            st.borrow_mut().custom_dictionary = txt
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(ToString::to_string)
                .collect();
        });
    }
    let dict_scroll = gtk4::ScrolledWindow::builder()
        .vexpand(true)
        .child(&dict_view)
        .build();
    text_page.append(&dict_scroll);
    stack.add_titled(&text_page, Some("text"), s.nav_text);

    // 6. Performance
    let perf = page_box();
    let prof_row = labelled_dropdown(
        "Performance profile",
        &["Low power (1 thread, lower CPU)", "Balanced (default)"],
        match initial_cfg.performance_profile {
            PerformanceProfile::LowPower => 0,
            PerformanceProfile::Balanced => 1,
        },
        {
            let st = Rc::clone(&cfg_state);
            move |idx| {
                st.borrow_mut().performance_profile = if idx == 0 {
                    PerformanceProfile::LowPower
                } else {
                    PerformanceProfile::Balanced
                };
            }
        },
    );
    let threads_spin = gtk4::SpinButton::with_range(1.0, 8.0, 1.0);
    threads_spin.set_value(initial_cfg.threads as f64);
    {
        let st = Rc::clone(&cfg_state);
        threads_spin.connect_value_changed(move |sp| {
            st.borrow_mut().threads = sp.value() as usize;
        });
    }
    let unload_spin = gtk4::SpinButton::with_range(30.0, 3600.0, 30.0);
    unload_spin.set_value(initial_cfg.unload_idle_secs as f64);
    {
        let st = Rc::clone(&cfg_state);
        unload_spin.connect_value_changed(move |sp| {
            st.borrow_mut().unload_idle_secs = sp.value() as u64;
        });
    }
    let keep_both = labelled_switch(
        "Keep both Bangla and English models warm (higher RAM)",
        initial_cfg.keep_both_languages_loaded,
        {
            let st = Rc::clone(&cfg_state);
            move |v| st.borrow_mut().keep_both_languages_loaded = v
        },
    );
    perf.append(&prof_row);
    perf.append(&labelled_widget(
        "Inference threads (Balanced)",
        &threads_spin,
    ));
    perf.append(&labelled_widget(
        "Unload worker after idle (seconds)",
        &unload_spin,
    ));
    perf.append(&keep_both);
    stack.add_titled(&perf, Some("performance"), s.nav_performance);

    // 7. Privacy
    let privacy = page_box();
    let hist_row = labelled_switch(
        "Save local transcript history (off by default)",
        initial_cfg.history_enabled,
        {
            let st = Rc::clone(&cfg_state);
            move |v| st.borrow_mut().history_enabled = v
        },
    );
    let clear_hist = gtk4::Button::with_label("Delete all local history");
    clear_hist.add_css_class("swar-btn-danger");
    {
        let hist_path = paths.history_file();
        clear_hist.connect_clicked(move |_| {
            let _ = std::fs::remove_file(&hist_path);
        });
    }
    let warn_lbl = gtk4::Label::new(Some(s.clipboard_warning));
    warn_lbl.set_wrap(true);
    warn_lbl.set_xalign(0.0);
    warn_lbl.add_css_class("swar-muted");
    privacy.append(&hist_row);
    privacy.append(&clear_hist);
    privacy.append(&warn_lbl);
    stack.add_titled(&privacy, Some("privacy"), s.nav_privacy);

    // Bottom Save / Close bar
    let outer = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    split.append(&sidebar);
    split.append(&stack);
    split.set_vexpand(true);

    let footer = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    footer.set_halign(gtk4::Align::End);
    footer.set_margin_top(8);
    footer.set_margin_bottom(12);
    footer.set_margin_end(16);

    let close_btn = gtk4::Button::with_label(s.btn_close);
    close_btn.add_css_class("swar-btn");
    let save_btn = gtk4::Button::with_label(s.btn_save);
    save_btn.add_css_class("swar-btn-primary");

    {
        let win = window.clone();
        close_btn.connect_clicked(move |_| win.close());
    }
    {
        let p = paths.clone();
        let st = Rc::clone(&cfg_state);
        let win = window.clone();
        let save_notice = gtk4::Label::new(None);
        save_notice.set_xalign(0.0);
        save_notice.add_css_class("swar-error-text");
        footer.prepend(&save_notice);
        save_btn.connect_clicked(move |button| {
            let cfg = st.borrow().clone();
            button.set_sensitive(false);
            let button = button.clone();
            let win = win.clone();
            let notice = save_notice.clone();
            ipc::send_request_on_main(
                p.clone(),
                ClientRequest::UpdateConfig { config: cfg },
                move |result| {
                    button.set_sensitive(true);
                    match result {
                        Ok(DaemonResponse::Ok { .. }) => win.close(),
                        Ok(DaemonResponse::Error { message, .. }) => notice.set_text(&message),
                        Ok(_) => notice.set_text("Unexpected save response."),
                        Err(err) => notice.set_text(&format!("Could not save settings: {err}")),
                    }
                },
            );
        });
    }

    footer.append(&close_btn);
    footer.append(&save_btn);
    outer.append(&split);
    outer.append(&footer);

    window.set_child(Some(&outer));
    window.present();
}

fn page_box() -> gtk4::Box {
    let b = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    b.set_margin_top(16);
    b.set_margin_bottom(16);
    b.set_margin_start(16);
    b.set_margin_end(16);
    b
}

fn section_label(text: &str) -> gtk4::Label {
    let l = gtk4::Label::new(Some(text));
    l.set_xalign(0.0);
    l.add_css_class("swar-label");
    l
}

fn labelled_switch(text: &str, active: bool, on_change: impl Fn(bool) + 'static) -> gtk4::Box {
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    let lbl = gtk4::Label::new(Some(text));
    lbl.set_xalign(0.0);
    lbl.set_hexpand(true);
    lbl.set_wrap(true);
    let sw = gtk4::Switch::new();
    sw.set_active(active);
    sw.set_valign(gtk4::Align::Center);
    sw.connect_state_set(move |_, val| {
        on_change(val);
        gtk4::glib::Propagation::Proceed
    });
    row.append(&lbl);
    row.append(&sw);
    row
}

fn labelled_dropdown(
    text: &str,
    items: &[&str],
    selected: u32,
    on_change: impl Fn(u32) + 'static,
) -> gtk4::Box {
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    let lbl = gtk4::Label::new(Some(text));
    lbl.set_xalign(0.0);
    lbl.set_hexpand(true);
    let dd = gtk4::DropDown::from_strings(items);
    dd.set_selected(selected);
    dd.connect_selected_notify(move |d| on_change(d.selected()));
    row.append(&lbl);
    row.append(&dd);
    row
}

fn labelled_widget(text: &str, widget: &impl IsA<gtk4::Widget>) -> gtk4::Box {
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    let lbl = gtk4::Label::new(Some(text));
    lbl.set_xalign(0.0);
    lbl.set_hexpand(true);
    row.append(&lbl);
    row.append(widget);
    row
}

fn snippet_block(snippet: &str, copy_label: &str) -> gtk4::Box {
    let box_v = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    let lbl = gtk4::Label::new(Some(snippet));
    lbl.set_xalign(0.0);
    lbl.set_selectable(true);
    lbl.add_css_class("swar-snippet");
    let copy = gtk4::Button::with_label(copy_label);
    copy.add_css_class("swar-btn");
    copy.set_halign(gtk4::Align::End);
    let text = snippet.to_string();
    copy.connect_clicked(move |_| {
        let text = text.clone();
        std::thread::spawn(move || {
            let _ = HyprlandPlatform::new().copy_to_clipboard(&text);
        });
    });
    box_v.append(&lbl);
    box_v.append(&copy);
    box_v
}
