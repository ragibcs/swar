use crate::ipc;
use crate::review;
use gtk4::glib;
use gtk4::pango;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use swar_core::i18n;
use swar_core::{
    ClientRequest, Config, DaemonEvent, DaemonResponse, Language, OutputMode, SessionState,
    SwarPaths,
};

struct OverlayState {
    session_id: u64,
    state: SessionState,
    language: Language,
    rms_history: [f32; 8],
    recoverable_text: Option<String>,
    hide_at: Option<Instant>,
    review_open: bool,
}

impl Default for OverlayState {
    fn default() -> Self {
        Self {
            session_id: 0,
            state: SessionState::Idle,
            language: Language::Bn,
            rms_history: [0.05; 8],
            recoverable_text: None,
            hide_at: None,
            review_open: false,
        }
    }
}

impl OverlayState {
    fn review_closed(&mut self) {
        self.review_open = false;
        self.hide_at = Some(Instant::now());
    }
}

pub fn open_overlay_window(
    app: &gtk4::Application,
    paths: SwarPaths,
    cfg: Config,
    stay_alive: bool,
) {
    let str_tbl = i18n::strings(cfg.ui_locale);
    let window = gtk4::ApplicationWindow::builder()
        .application(app)
        .title(str_tbl.app_name)
        .decorated(false)
        .resizable(false)
        .default_width(420)
        .default_height(96)
        .build();
    window.add_css_class("swar-overlay");

    // Configure Wayland layer-shell so the overlay floats above all windows WITHOUT taking keyboard focus.
    if gtk4_layer_shell::is_supported() {
        window.init_layer_shell();
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_anchor(Edge::Bottom, true);
        window.set_margin(Edge::Bottom, 28);
        window.set_namespace(Some("swar-overlay"));
    }

    let card = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    card.add_css_class("swar-card");
    card.set_size_request(420, 96);

    // Top bar: status dot + state word + timer + level meter + language toggle
    let top = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);

    let dot = gtk4::Label::new(Some("●"));
    dot.add_css_class("swar-dot-idle");

    let state_label = gtk4::Label::new(Some(str_tbl.state_preparing));
    state_label.add_css_class("swar-label");
    state_label.set_xalign(0.0);

    let timer_label = gtk4::Label::new(Some("00:00"));
    timer_label.add_css_class("swar-timer");

    let ui_state = Rc::new(RefCell::new(OverlayState {
        language: cfg.default_language,
        ..OverlayState::default()
    }));

    let meter = gtk4::DrawingArea::new();
    meter.set_content_width(64);
    meter.set_content_height(20);
    meter.set_hexpand(true);
    let meter_state = Rc::clone(&ui_state);
    meter.set_draw_func(move |_area, cr, width, height| {
        let bars = meter_state.borrow().rms_history;
        let bar_w = (width as f64 / (bars.len() as f64 * 1.6)).max(3.0);
        let gap = 3.0;
        let start_x = 4.0;
        cr.set_source_rgba(0.55, 0.65, 0.95, 0.9);
        for (i, &lvl) in bars.iter().enumerate() {
            let norm = (lvl * 4.5).clamp(0.12, 1.0) as f64;
            let bar_h = (height as f64 * norm).max(3.0);
            let x = start_x + i as f64 * (bar_w + gap);
            let y = (height as f64 - bar_h) * 0.5;
            cr.rectangle(x, y, bar_w, bar_h);
            let _ = cr.fill();
        }
    });

    let lang_btn = gtk4::Button::with_label(&language_button_label(cfg.default_language));
    lang_btn.add_css_class("swar-btn");
    lang_btn.add_css_class("swar-language");
    lang_btn.set_tooltip_text(Some("Switch language (starts new session)"));

    top.append(&dot);
    top.append(&state_label);
    top.append(&timer_label);
    top.append(&meter);
    top.append(&lang_btn);

    // Middle: 2-line live transcript (full contrast committed + dimmed unfinished tail)
    let transcript_label = gtk4::Label::new(None);
    transcript_label.add_css_class("swar-transcript");
    transcript_label.set_xalign(0.0);
    transcript_label.set_wrap(true);
    transcript_label.set_wrap_mode(pango::WrapMode::WordChar);
    transcript_label.set_lines(2);
    transcript_label.set_ellipsize(pango::EllipsizeMode::Start);
    transcript_label.set_use_markup(true);

    // Bottom actions
    let actions = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    actions.set_halign(gtk4::Align::End);

    let copy_btn = gtk4::Button::with_label(str_tbl.btn_copy);
    copy_btn.add_css_class("swar-btn");
    copy_btn.set_visible(false);

    let retry_btn = gtk4::Button::with_label(str_tbl.btn_retry);
    retry_btn.add_css_class("swar-btn");
    retry_btn.set_visible(false);

    let cancel_btn = gtk4::Button::with_label(str_tbl.btn_cancel);
    cancel_btn.set_tooltip_text(Some("Discard this dictation"));
    cancel_btn.add_css_class("swar-btn");

    let stop_btn = gtk4::Button::with_label(str_tbl.btn_stop);
    stop_btn.set_tooltip_text(Some("Finish dictation and insert recognized text"));
    stop_btn.add_css_class("swar-btn-primary");

    actions.append(&copy_btn);
    actions.append(&retry_btn);
    actions.append(&cancel_btn);
    actions.append(&stop_btn);

    card.append(&top);
    card.append(&transcript_label);
    card.append(&actions);
    window.set_child(Some(&card));

    // Wire button actions via IPC
    {
        let p = paths.clone();
        cancel_btn.connect_clicked(move |_| {
            let _ = ipc::send_request_background(p.clone(), ClientRequest::Cancel);
        });
    }
    {
        let p = paths.clone();
        stop_btn.connect_clicked(move |_| {
            let _ = ipc::send_request_background(p.clone(), ClientRequest::Stop);
        });
    }
    {
        let p = paths.clone();
        let st = Rc::clone(&ui_state);
        let state_label = state_label.clone();
        lang_btn.connect_clicked(move |btn| {
            let next = st.borrow().language.toggle();
            btn.set_sensitive(false);
            let btn = btn.clone();
            let state_label = state_label.clone();
            ipc::send_request_on_main(
                p.clone(),
                ClientRequest::SetLanguage { language: next },
                move |result| {
                    btn.set_sensitive(true);
                    match result {
                        Ok(DaemonResponse::Ok { .. }) => {
                            btn.set_label(&language_button_label(next))
                        }
                        Ok(DaemonResponse::Error { message, .. }) => {
                            state_label.set_text(&message);
                            state_label.add_css_class("swar-error-text");
                        }
                        Ok(_) => state_label.set_text("Could not switch language."),
                        Err(err) => state_label.set_text(&format!("Language switch failed: {err}")),
                    }
                },
            );
        });
    }
    {
        let p = paths.clone();
        let st = Rc::clone(&ui_state);
        retry_btn.connect_clicked(move |_| {
            let lang = st.borrow().language;
            let _ = ipc::send_request_background(
                p.clone(),
                ClientRequest::Start {
                    language: Some(lang),
                },
            );
        });
    }
    {
        let p = paths.clone();
        let st = Rc::clone(&ui_state);
        copy_btn.connect_clicked(move |_| {
            let (sid, text) = {
                let s = st.borrow();
                (s.session_id, s.recoverable_text.clone())
            };
            if let Some(txt) = text {
                let _ = ipc::send_request_background(
                    p.clone(),
                    ClientRequest::Deliver {
                        session_id: sid,
                        text: txt,
                        mode: OutputMode::Copy,
                    },
                );
            }
        });
    }

    // Channel from daemon subscriber thread to GTK main loop
    let (tx, rx) = mpsc::channel::<Option<DaemonEvent>>();
    let tx_disc = tx.clone();
    ipc::spawn_event_subscriber(
        paths.clone(),
        move |evt| {
            let _ = tx.send(Some(evt));
        },
        move || {
            let _ = tx_disc.send(None);
        },
    );

    let app_weak = app.downgrade();
    let win_weak = window.downgrade();
    let locale = cfg.ui_locale;
    let bangla_digits = cfg.bangla_digits;
    let poll_paths = paths.clone();

    glib::timeout_add_local(Duration::from_millis(50), move || {
        let Some(win) = win_weak.upgrade() else {
            return glib::ControlFlow::Break;
        };

        while let Ok(msg) = rx.try_recv() {
            match msg {
                None => {
                    if !stay_alive && !ui_state.borrow().review_open {
                        win.close();
                        return glib::ControlFlow::Break;
                    }
                }
                Some(event) => {
                    handle_event(
                        event,
                        &win,
                        &app_weak,
                        &poll_paths,
                        locale,
                        bangla_digits,
                        &ui_state,
                        &dot,
                        &state_label,
                        &timer_label,
                        &meter,
                        &lang_btn,
                        &transcript_label,
                        &copy_btn,
                        &retry_btn,
                        &cancel_btn,
                        &stop_btn,
                    );
                }
            }
        }

        let should_exit = {
            let st = ui_state.borrow();
            st.hide_at.is_some_and(|t| Instant::now() >= t) && !stay_alive && !st.review_open
        };
        if should_exit {
            win.close();
            return glib::ControlFlow::Break;
        }

        glib::ControlFlow::Continue
    });

    window.present();
}

#[allow(clippy::too_many_arguments)]
fn handle_event(
    event: DaemonEvent,
    win: &gtk4::ApplicationWindow,
    app_weak: &glib::WeakRef<gtk4::Application>,
    paths: &SwarPaths,
    locale: swar_core::UiLocale,
    bangla_digits: bool,
    ui_state: &Rc<RefCell<OverlayState>>,
    dot: &gtk4::Label,
    state_label: &gtk4::Label,
    timer_label: &gtk4::Label,
    meter: &gtk4::DrawingArea,
    lang_btn: &gtk4::Button,
    transcript_label: &gtk4::Label,
    copy_btn: &gtk4::Button,
    retry_btn: &gtk4::Button,
    cancel_btn: &gtk4::Button,
    stop_btn: &gtk4::Button,
) {
    let s = i18n::strings(locale);
    match event {
        DaemonEvent::StateChanged {
            session_id,
            state,
            language,
            elapsed_ms,
        } => {
            {
                let mut st = ui_state.borrow_mut();
                st.session_id = session_id;
                st.state = state;
                st.language = language;
                st.hide_at = None;
            }
            lang_btn.set_label(&language_button_label(language));
            timer_label.set_text(&fmt_elapsed(elapsed_ms));
            state_label.remove_css_class("swar-error-text");
            copy_btn.set_visible(false);
            retry_btn.set_visible(false);

            match state {
                SessionState::Preparing => {
                    win.set_visible(true);
                    dot.remove_css_class("swar-dot-recording");
                    dot.add_css_class("swar-dot-idle");
                    state_label.set_text(s.state_preparing);
                    transcript_label.set_markup("");
                    cancel_btn.set_label(s.btn_cancel);
                    cancel_btn.set_visible(true);
                    stop_btn.set_visible(false);
                }
                SessionState::Recording => {
                    win.set_visible(true);
                    dot.remove_css_class("swar-dot-idle");
                    dot.add_css_class("swar-dot-recording");
                    state_label.set_text(s.state_recording);
                    cancel_btn.set_label(s.btn_cancel);
                    cancel_btn.set_visible(true);
                    stop_btn.set_visible(true);
                }
                SessionState::Finalizing => {
                    win.set_visible(true);
                    dot.remove_css_class("swar-dot-recording");
                    dot.add_css_class("swar-dot-idle");
                    state_label.set_text(s.state_finalizing);
                    cancel_btn.set_label(s.btn_cancel);
                    cancel_btn.set_visible(true);
                    stop_btn.set_visible(false);
                }
                SessionState::Ready | SessionState::Delivering => {}
                SessionState::Idle => {
                    // Schedule clean exit after short grace window so toast can display
                    let mut st = ui_state.borrow_mut();
                    if st.hide_at.is_none() {
                        st.hide_at = Some(Instant::now() + Duration::from_millis(300));
                    }
                }
            }
        }
        DaemonEvent::TranscriptUpdated {
            committed,
            unfinished,
            ..
        } => {
            let mut markup = String::new();
            if !committed.is_empty() {
                markup.push_str(&glib::markup_escape_text(&committed));
            }
            if !unfinished.is_empty() {
                if !markup.is_empty() {
                    markup.push(' ');
                }
                markup.push_str("<span alpha=\"60%\">");
                markup.push_str(&glib::markup_escape_text(&unfinished));
                markup.push_str("</span>");
            }
            transcript_label.set_markup(&markup);
        }
        DaemonEvent::AudioLevel {
            rms, elapsed_ms, ..
        } => {
            timer_label.set_text(&fmt_elapsed(elapsed_ms));
            {
                let mut st = ui_state.borrow_mut();
                st.rms_history.rotate_left(1);
                st.rms_history[7] = rms;
            }
            meter.queue_draw();
        }
        DaemonEvent::Delivered { mode, message, .. } => {
            dot.remove_css_class("swar-dot-recording");
            dot.add_css_class("swar-dot-idle");
            let label = match mode {
                OutputMode::Insert => s.state_inserted,
                OutputMode::Copy => s.state_copied,
                OutputMode::Review => s.state_copied,
            };
            state_label.set_text(if message.is_empty() { label } else { &message });
            cancel_btn.set_visible(false);
            stop_btn.set_visible(false);
            ui_state.borrow_mut().hide_at = Some(Instant::now() + Duration::from_millis(1500));
        }
        DaemonEvent::NeedsReview {
            session_id,
            text,
            reason,
            incomplete,
            already_inserted,
        } => {
            win.set_visible(false);
            let lang = ui_state.borrow().language;
            ui_state.borrow_mut().review_open = true;
            if let Some(app) = app_weak.upgrade() {
                let review_window = review::open_review_window(
                    &app,
                    paths.clone(),
                    locale,
                    lang,
                    bangla_digits,
                    session_id,
                    text,
                    reason,
                    incomplete,
                    already_inserted,
                );
                let state = Rc::clone(ui_state);
                review_window.connect_destroy(move |_| state.borrow_mut().review_closed());
            }
        }
        DaemonEvent::Error {
            session_id,
            message,
            recoverable_text,
            ..
        } => {
            win.set_visible(true);
            dot.remove_css_class("swar-dot-idle");
            dot.add_css_class("swar-dot-recording");
            state_label.add_css_class("swar-error-text");
            state_label.set_text(&message);
            {
                let mut st = ui_state.borrow_mut();
                if let Some(sid) = session_id {
                    st.session_id = sid;
                }
                st.recoverable_text = recoverable_text.clone();
                st.hide_at = None;
            }
            if let Some(txt) = recoverable_text {
                transcript_label.set_markup(&glib::markup_escape_text(&txt));
                copy_btn.set_visible(true);
            } else {
                copy_btn.set_visible(false);
            }
            retry_btn.set_visible(true);
            stop_btn.set_visible(false);
            cancel_btn.set_label(s.btn_close);
            cancel_btn.set_visible(true);
        }
        DaemonEvent::ModelProgress { .. } => {}
    }
}

fn fmt_elapsed(elapsed_ms: u64) -> String {
    let secs = elapsed_ms / 1000;
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

fn language_button_label(language: Language) -> String {
    format!("{} ▾", language.display_name())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_review_allows_on_demand_overlay_to_exit() {
        let mut state = OverlayState {
            review_open: true,
            ..OverlayState::default()
        };
        state.review_closed();
        assert!(!state.review_open);
        assert!(state.hide_at.is_some());
    }

    #[test]
    fn language_choice_is_visible_in_popup() {
        assert_eq!(language_button_label(Language::Bn), "বাংলা ▾");
        assert_eq!(language_button_label(Language::En), "English ▾");
    }
}
