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

#[test]
fn a_heic_image_becomes_one_that_can_be_decoded() {
    let reader = cerebri_ocr::system().unwrap();
    let png = reader.convert(include_bytes!("mixed.heic")).unwrap();
    let (a, b) = (image::load_from_memory(&png).unwrap(), include_bytes!("mixed.png"));
    let b = image::load_from_memory(b).unwrap();
    assert_eq!((a.width(), a.height()), (b.width(), b.height()));
    let text: String = reader.recognize(&png).unwrap().iter().map(|l| l.text.clone()).collect();
    assert!(text.contains("Performance"), "{text}");
    assert!(reader.convert(b"nothing").is_err());
}

#[test]
fn a_pdf_gives_its_pages_with_text_in_place() {
    let reader = cerebri_ocr::system().unwrap();
    let bytes = include_bytes!("report.pdf");
    let pdf = reader.pdf(bytes).unwrap();
    assert_eq!(pdf.title.as_deref(), Some("Quarterly Report"));
    assert_eq!(pdf.sheets.len(), 2);
    let (first, turned) = (&pdf.sheets[0], &pdf.sheets[1]);
    assert_eq!((first.width, first.height), (400.0, 300.0));
    assert_eq!(first.lines[2].text, "全文检索必须能搜到两个字的词。");
    assert!(first.lines[0].y < first.lines[1].y && first.lines[0].x < 0.15);
    // The second page is turned: its size, its text boxes and its image agree.
    assert_eq!((turned.width, turned.height), (300.0, 400.0));
    let line = &turned.lines[0];
    assert!(line.height > line.width && line.x > 0.5 && line.y < 0.2, "{line:?}");
    let image = image::load_from_memory(&reader.pdf_page(bytes, 1, 600).unwrap()).unwrap();
    assert_eq!((image.width(), image.height()), (600, 800));
    let gray = image.to_luma8();
    let dark = |x0: f64, y0: f64, w: f64, h: f64| {
        let part = image::imageops::crop_imm(
            &gray,
            (x0 * 600.0) as u32,
            (y0 * 800.0) as u32,
            (w * 600.0) as u32,
            (h * 800.0) as u32,
        );
        part.to_image().pixels().filter(|p| p[0] < 100).count()
    };
    assert!(dark(line.x, line.y, line.width, line.height) > 50, "the text is where it says");
    assert_eq!(dark(0.0, 0.0, 0.3, 1.0), 0);
    assert!(reader.pdf_page(bytes, 2, 600).is_err() && reader.pdf(b"%PDF-1.4 nothing").is_err());
}

#[test]
fn a_scan_has_no_text_of_its_own() {
    let reader = cerebri_ocr::system().unwrap();
    let bytes = include_bytes!("scan.pdf");
    assert!(reader.pdf(bytes).unwrap().sheets[0].lines.is_empty());
    let page = reader.pdf_page(bytes, 0, 1600).unwrap();
    let text: String = reader.recognize(&page).unwrap().iter().map(|l| l.text.clone()).collect();
    assert!(text.contains("Performance"), "{text}");
}
