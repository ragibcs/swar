use crate::config::UiLocale;

/// Localized UI strings (English and Bangla) kept in a single table.
pub struct Strings {
    pub app_name: &'static str,
    pub state_preparing: &'static str,
    pub state_recording: &'static str,
    pub state_finalizing: &'static str,
    pub state_inserted: &'static str,
    pub state_copied: &'static str,
    pub btn_cancel: &'static str,
    pub btn_stop: &'static str,
    pub btn_retry: &'static str,
    pub btn_copy: &'static str,
    pub btn_close: &'static str,
    pub btn_discard: &'static str,
    pub btn_insert: &'static str,
    pub btn_save: &'static str,
    pub btn_install: &'static str,
    pub btn_remove: &'static str,
    pub btn_copy_snippet: &'static str,
    pub review_title: &'static str,
    pub review_raw_toggle: &'static str,
    pub review_focus_changed: &'static str,
    pub settings_title: &'static str,
    pub nav_general: &'static str,
    pub nav_audio: &'static str,
    pub nav_models: &'static str,
    pub nav_shortcuts: &'static str,
    pub nav_text: &'static str,
    pub nav_performance: &'static str,
    pub nav_privacy: &'static str,
    pub first_run_title: &'static str,
    pub clipboard_warning: &'static str,
    pub err_mic_disconnected: &'static str,
    pub err_no_speech: &'static str,
    pub err_queue_overflow: &'static str,
    pub err_worker_failed: &'static str,
    pub err_model_corrupt: &'static str,
    pub err_offline_blocked: &'static str,
}

pub const EN: Strings = Strings {
    app_name: "Swar",
    state_preparing: "Loading model…",
    state_recording: "Recording",
    state_finalizing: "Finishing…",
    state_inserted: "Inserted",
    state_copied: "Copied",
    btn_cancel: "Cancel",
    btn_stop: "Stop",
    btn_retry: "Retry",
    btn_copy: "Copy",
    btn_close: "Close",
    btn_discard: "Discard",
    btn_insert: "Insert",
    btn_save: "Save",
    btn_install: "Install",
    btn_remove: "Remove",
    btn_copy_snippet: "Copy snippet",
    review_title: "Swar: Review",
    review_raw_toggle: "Raw",
    review_focus_changed: "Focus changed, so nothing was pasted.",
    settings_title: "Swar: Settings",
    nav_general: "General",
    nav_audio: "Audio",
    nav_models: "Models",
    nav_shortcuts: "Shortcuts",
    nav_text: "Text",
    nav_performance: "Performance",
    nav_privacy: "Privacy",
    first_run_title: "Swar: Welcome",
    clipboard_warning: "Note: Clipboard managers may keep pasted text in their history.",
    err_mic_disconnected: "Microphone disconnected",
    err_no_speech: "No speech detected",
    err_queue_overflow: "Part of the recording was missed",
    err_worker_failed: "Processing failed",
    err_model_corrupt: "Model file is damaged",
    err_offline_blocked: "Offline mode is on; downloads are blocked",
};

pub const BN: Strings = Strings {
    app_name: "স্বর",
    state_preparing: "মডেল লোড হচ্ছে…",
    state_recording: "রেকর্ডিং চলছে",
    state_finalizing: "সম্পন্ন হচ্ছে…",
    state_inserted: "বসানো হয়েছে",
    state_copied: "কপি হয়েছে",
    btn_cancel: "বাতিল",
    btn_stop: "থামান",
    btn_retry: "আবার চেষ্টা",
    btn_copy: "কপি করুন",
    btn_close: "বন্ধ করুন",
    btn_discard: "বাদ দিন",
    btn_insert: "বসান",
    btn_save: "সংরক্ষণ",
    btn_install: "ইনস্টল",
    btn_remove: "মুছুন",
    btn_copy_snippet: "কোড কপি করুন",
    review_title: "স্বর: পর্যালোচনা",
    review_raw_toggle: "কাঁচা টেক্সট",
    review_focus_changed: "উইন্ডো ফোকাস বদলেছে, তাই পেস্ট করা হয়নি।",
    settings_title: "স্বর: সেটিংস",
    nav_general: "সাধারণ",
    nav_audio: "অডিও",
    nav_models: "মডেল",
    nav_shortcuts: "শর্টকাট",
    nav_text: "টেক্সট",
    nav_performance: "পারফরম্যান্স",
    nav_privacy: "গোপনীয়তা",
    first_run_title: "স্বর: স্বাগতম",
    clipboard_warning: "দ্রষ্টব্য: ক্লিপবোর্ড ম্যানেজার পেস্ট করা টেক্সট সংরক্ষণ করে রাখতে পারে।",
    err_mic_disconnected: "মাইক্রোফোন সংযোগ বিচ্ছিন্ন হয়েছে",
    err_no_speech: "কোনো কথা শোনা যায়নি",
    err_queue_overflow: "রেকর্ডিংয়ের কিছু অংশ বাদ পড়েছে",
    err_worker_failed: "প্রসেসিং ব্যর্থ হয়েছে",
    err_model_corrupt: "মডেল ফাইলটি ক্ষতিগ্রস্ত হয়েছে",
    err_offline_blocked: "অফলাইন মোড চালু আছে; ডাউনলোড বন্ধ রাখা হয়েছে",
};

pub const fn strings(locale: UiLocale) -> &'static Strings {
    match locale {
        UiLocale::En => &EN,
        UiLocale::Bn => &BN,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_locales_are_populated() {
        assert!(!strings(UiLocale::En).state_recording.is_empty());
        assert!(!strings(UiLocale::Bn).state_recording.is_empty());
        assert_ne!(
            strings(UiLocale::En).state_recording,
            strings(UiLocale::Bn).state_recording
        );
    }
}
