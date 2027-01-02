use reticle_core::config::Config;

// Alone in its file, because the variable is shared by every test of a process.
#[test]
fn tesseract_lang_wins_over_the_configured_language() {
    let config = Config {
        ocr_lang: "fra".to_string(),
        ..Config::default()
    };
    unsafe { std::env::remove_var("TESSERACT_LANG") };
    assert_eq!(config.sanitized_ocr_lang(), "fra");
    unsafe { std::env::set_var("TESSERACT_LANG", "deu") };
    assert_eq!(config.sanitized_ocr_lang(), "deu");
}
