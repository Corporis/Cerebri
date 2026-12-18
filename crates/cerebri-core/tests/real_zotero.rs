//! A sync against the Zotero running on this Mac, into a library in a temporary
//! folder. It needs Zotero open, so run it by hand:
//! cargo test -p cerebri-core --test real_zotero -- --ignored --nocapture

use cerebri_core::page::Fetcher;
use cerebri_core::{Filter, Kind, Library, ZOTERO_LOCAL_API};
use url::Url;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Zotero open; see the top of the file"]
async fn the_users_zotero_comes_in_once() {
    let folder = tempfile::TempDir::new().unwrap();
    let library = Library::open(
        &folder.path().join("files"),
        &folder.path().join("data"),
        None,
        Fetcher::new(),
    )
    .await
    .unwrap();
    let zotero = Url::parse(ZOTERO_LOCAL_API).unwrap();
    let first = library.sync_zotero(&zotero).await.unwrap();
    println!("first sync: {first:?}");
    assert!(first.added > 0, "Zotero has no annotations with words");
    let again = library.sync_zotero(&zotero).await.unwrap();
    assert_eq!((again.added, again.known, again.skipped), (0, first.added, first.skipped));

    let filter = Filter { kind: Some(Kind::Text), ..Filter::default() };
    let page = library.find(&filter, 0, 100).await.unwrap();
    let (mut with_file, mut with_doi) = (0, 0);
    for hit in &page.hits {
        let source = hit.item.source().unwrap();
        with_file += usize::from(source.document.is_some_and(|d| d.starts_with("file://")));
        let doi = source
            .extra
            .as_ref()
            .and_then(|e| e.pointer("/zotero/item/DOI"))
            .and_then(|d| d.as_str());
        with_doi += usize::from(doi.is_some_and(|d| !d.is_empty()));
    }
    println!(
        "of {} read back: {with_file} with their PDF, {with_doi} with a DOI in extra",
        page.hits.len()
    );
}
