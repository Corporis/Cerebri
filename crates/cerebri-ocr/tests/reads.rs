#![cfg(target_os = "macos")]

/// A drawn sample. Real captures are measured apart and stay out of the repository.
#[test]
fn reads_chinese_and_english_with_places() {
    let engine = cerebri_ocr::system().expect("macOS has an engine");
    let lines = engine.recognize(include_bytes!("mixed.png")).unwrap();
    let text: String = lines.iter().map(|l| l.text.replace(' ', "") + "\n").collect();
    for expected in ["性能报告", "Performance", "启动时间", "6.0ms", "全文检索", "cargotest"]
    {
        assert!(text.contains(expected), "{expected} is missing in {text}");
    }
    let title = lines.iter().find(|l| l.text.contains("性能")).unwrap();
    let last = lines.iter().find(|l| l.text.contains("cargo")).unwrap();
    assert!(title.y < last.y, "places are measured from the top");
    assert!(lines.iter().all(|l| l.x >= 0.0 && l.x + l.width <= 1.01 && l.height > 0.0));
}

#[test]
fn an_unreadable_file_is_an_error_and_not_a_crash() {
    assert!(cerebri_ocr::system().unwrap().recognize(b"not an image").is_err());
}
