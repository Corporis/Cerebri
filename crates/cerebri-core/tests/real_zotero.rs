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
    let (mut with_work, mut with_doi) = (0, 0);
    for hit in &page.hits {
        let provenance = library.provenance(&hit.item).await.unwrap().unwrap();
        assert_eq!(provenance.level, cerebri_core::Level::Synced);
        assert!(provenance.open_url.unwrap().starts_with("zotero://open-pdf/library/items/"));
        with_work += usize::from(provenance.work.is_some());
        with_doi += usize::from(provenance.work.is_some_and(|w| w.doi.is_some()));
    }
    println!("of {} read back: {with_work} with a work, {with_doi} with a DOI", page.hits.len());
}
