use gtk4::gdk;

/// Visual rules from `docs/PLAN.md`:
/// - Spacing: 4, 8, 12, 16, 24 px
/// - Radius: 14 px overlay, 8 px controls
/// - Fonts: System UI font with Noto Sans Bengali fallback
/// - Text size: 15 px transcript, 13 px labels
/// - Follow system light & dark theme; red only for recording indicator & errors
pub const APP_CSS: &str = r#"
window.swar-overlay {
    background-color: transparent;
}

.swar-card {
    background-color: alpha(@window_bg_color, 0.97);
    color: @window_fg_color;
    border: 1px solid alpha(@window_fg_color, 0.14);
    border-radius: 16px;
    padding: 10px 14px;
    box-shadow: 0 6px 20px alpha(black, 0.22);
    font-family: system-ui, "Noto Sans Bengali", "Noto Sans", sans-serif;
}

.swar-label {
    font-size: 13px;
    font-weight: 600;
}

.swar-timer {
    font-size: 13px;
    font-variant-numeric: tabular-nums;
    opacity: 0.78;
}

.swar-transcript {
    font-size: 15px;
    line-height: 1.38;
    font-family: system-ui, "Noto Sans Bengali", "Noto Sans", sans-serif;
}

.swar-language {
    background-color: alpha(@accent_bg_color, 0.14);
    color: @window_fg_color;
    font-weight: 600;
}

.swar-dot-recording {
    color: #e01b24;
    font-size: 14px;
}

.swar-dot-idle {
    color: @accent_bg_color;
    font-size: 14px;
}

.swar-error-text {
    color: #e01b24;
    font-size: 13px;
    font-weight: 600;
}

.swar-btn {
    border-radius: 8px;
    min-height: 32px;
    padding: 4px 12px;
    font-size: 13px;
}

.swar-btn-primary {
    border-radius: 8px;
    min-height: 32px;
    padding: 4px 14px;
    font-size: 13px;
    background-color: @accent_bg_color;
    color: @accent_fg_color;
}

.swar-btn-danger {
    border-radius: 8px;
    min-height: 32px;
    padding: 4px 12px;
    font-size: 13px;
    color: #e01b24;
}

.swar-snippet {
    font-family: monospace;
    font-size: 12px;
    padding: 10px;
    border-radius: 8px;
    background-color: alpha(@window_fg_color, 0.06);
}

.swar-muted {
    font-size: 12px;
    opacity: 0.72;
}
"#;

pub fn install_css() {
    let provider = gtk4::CssProvider::new();
    provider.load_from_data(APP_CSS);
    if let Some(display) = gdk::Display::default() {
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}
