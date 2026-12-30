use crate::ipc;
use gtk4::glib;
use gtk4::prelude::*;
use std::time::Duration;
use swar_core::i18n;
use swar_core::transcript::apply_bangla_digits;
use swar_core::{
    ClientRequest, DaemonResponse, Language, OutputMode, SwarError, SwarPaths, UiLocale,
};

#[allow(clippy::too_many_arguments)]
pub fn open_review_window(
    app: &gtk4::Application,
    paths: SwarPaths,
    locale: UiLocale,
    language: Language,
    bangla_digits: bool,
    session_id: u64,
    raw_text: String,
    reason: String,
    incomplete: bool,
    already_inserted: bool,
) -> gtk4::ApplicationWindow {
    let s = i18n::strings(locale);
    let window = gtk4::ApplicationWindow::builder()
        .application(app)
        .title(s.review_title)
        .default_width(560)
        .default_height(360)
        .build();

    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    root.set_margin_top(16);
    root.set_margin_bottom(16);
    root.set_margin_start(16);
    root.set_margin_end(16);

    let reason_text = if incomplete && !already_inserted {
        format!("{} ({})", reason, s.err_queue_overflow)
    } else if reason.is_empty() {
        s.review_focus_changed.to_string()
    } else {
        reason
    };
    let banner = gtk4::Label::new(Some(&reason_text));
    banner.set_xalign(0.0);
    banner.set_wrap(true);
    banner.add_css_class("swar-label");

    let initial_formatted = if language == Language::Bn && bangla_digits {
        apply_bangla_digits(&raw_text)
    } else {
        raw_text.clone()
    };

    let buffer = gtk4::TextBuffer::new(None);
    buffer.set_text(&initial_formatted);

    let view = gtk4::TextView::with_buffer(&buffer);
    view.set_wrap_mode(gtk4::WrapMode::WordChar);
    view.set_top_margin(8);
    view.set_bottom_margin(8);
    view.set_left_margin(8);
    view.set_right_margin(8);
    view.add_css_class("swar-transcript");

    let scroller = gtk4::ScrolledWindow::builder()
        .vexpand(true)
        .hexpand(true)
        .child(&view)
        .build();

    let footer = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let raw_check = gtk4::CheckButton::with_label(s.review_raw_toggle);
    raw_check.set_hexpand(true);
    {
        let buf = buffer.clone();
        let raw_clone = raw_text.clone();
        let fmt_clone = initial_formatted.clone();
        raw_check.connect_toggled(move |chk| {
            if chk.is_active() {
                buf.set_text(&raw_clone);
            } else {
                buf.set_text(&fmt_clone);
            }
        });
    }

    let discard_btn = gtk4::Button::with_label(s.btn_discard);
    discard_btn.add_css_class("swar-btn");
    let copy_btn = gtk4::Button::with_label(s.btn_copy);
    copy_btn.add_css_class("swar-btn");
    let insert_btn = gtk4::Button::with_label(s.btn_insert);
    insert_btn.add_css_class("swar-btn-primary");
    // Never offer a second insertion when live dictation already pasted part
    // of this session into the target app.
    insert_btn.set_sensitive(!already_inserted);

    footer.append(&raw_check);
    footer.append(&discard_btn);
    footer.append(&copy_btn);
    footer.append(&insert_btn);

    let privacy_note = gtk4::Label::new(Some(s.clipboard_warning));
    privacy_note.set_xalign(0.0);
    privacy_note.set_wrap(true);
    privacy_note.add_css_class("swar-muted");

    root.append(&banner);
    root.append(&scroller);
    root.append(&footer);
    root.append(&privacy_note);
    window.set_child(Some(&root));

    {
        let p = paths.clone();
        let win = window.clone();
        let banner = banner.clone();
        discard_btn.connect_clicked(move |button| {
            button.set_sensitive(false);
            let button = button.clone();
            let win = win.clone();
            let banner = banner.clone();
            ipc::send_request_on_main(
                p.clone(),
                ClientRequest::Discard { session_id },
                move |result| complete_review_action(result, &win, &banner, &button),
            );
        });
    }
    {
        let p = paths.clone();
        let buf = buffer.clone();
        let win = window.clone();
        let banner = banner.clone();
        copy_btn.connect_clicked(move |button| {
            let text = read_buffer(&buf);
            button.set_sensitive(false);
            let button = button.clone();
            let win = win.clone();
            let banner = banner.clone();
            ipc::send_request_on_main(
                p.clone(),
                ClientRequest::Deliver {
                    session_id,
                    text,
                    mode: OutputMode::Copy,
                },
                move |result| complete_review_action(result, &win, &banner, &button),
            );
        });
    }
    {
        let p = paths.clone();
        let buf = buffer.clone();
        let win = window.clone();
        let banner = banner.clone();
        insert_btn.connect_clicked(move |button| {
            let text = read_buffer(&buf);
            button.set_sensitive(false);
            // Give Wayland a moment to return focus to the original text field.
            win.set_visible(false);
            let button = button.clone();
            let win = win.clone();
            let banner = banner.clone();
            let p = p.clone();
            glib::timeout_add_local_once(Duration::from_millis(150), move || {
                ipc::send_request_on_main(
                    p,
                    ClientRequest::Deliver {
                        session_id,
                        text,
                        mode: OutputMode::Insert,
                    },
                    move |result| complete_review_action(result, &win, &banner, &button),
                );
            });
        });
    }

    window.present();
    window
}

fn complete_review_action(
    result: Result<DaemonResponse, SwarError>,
    window: &gtk4::ApplicationWindow,
    banner: &gtk4::Label,
    button: &gtk4::Button,
) {
    match classify_review_result(result) {
        Ok(()) => window.close(),
        Err(message) => {
            banner.set_text(&message);
            button.set_sensitive(true);
            window.present();
        }
    }
}

fn classify_review_result(result: Result<DaemonResponse, SwarError>) -> Result<(), String> {
    match result {
        Ok(DaemonResponse::Ok { .. }) => Ok(()),
        Ok(DaemonResponse::Error { message, .. }) => Err(message),
        Ok(_) => Err("Unexpected response from Swar. Your text is still here.".into()),
        Err(error) => Err(error.to_string()),
    }
}

fn read_buffer(buf: &gtk4::TextBuffer) -> String {
    let start = buf.start_iter();
    let end = buf.end_iter();
    buf.text(&start, &end, false).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_stays_open_when_daemon_rejects_insert() {
        let result = classify_review_result(Ok(DaemonResponse::Error {
            code: "focus_changed".into(),
            message: "Focus changed".into(),
        }));
        assert_eq!(result, Err("Focus changed".into()));
        assert!(classify_review_result(Ok(DaemonResponse::Ok { message: None })).is_ok());
    }
}
