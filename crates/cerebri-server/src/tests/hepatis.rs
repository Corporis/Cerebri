//! `cerebri keep`: what Hepatis kept, saved through the public API.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use cerebri_core::{Intent, Kind};

use super::*;
use crate::agents::token_file;
use crate::client::{self, OWN, OWN_SCOPES};
use crate::hepatis::{Outcome, keep};

const REPORT: &[u8] = include_bytes!("../../../cerebri-ocr/tests/report.pdf");

/// The command line's own client, as `cerebri keep` makes it.
async fn keeper(service: &super::Service, folder: &Path) -> client::Service {
    let own = token_file(OWN);
    service.library.local_token(&own, "Command line", &OWN_SCOPES).await.unwrap();
    let port = service.base.rsplit(':').next().unwrap().parse().unwrap();
    client::Service::new(&folder.join("data"), port, OWN).unwrap()
}

/// What Hepatis writes on standard input for a kept copy.
fn kept(key: &str, item: Value) -> String {
    let mut item = item;
    for (name, value) in [
        ("title", json!("A title")),
        ("application", json!("com.apple.Safari")),
        ("first_copied_at", json!("2026-12-18T09:58:12Z")),
        ("last_copied_at", json!("2026-12-18T10:00:00Z")),
        ("number_of_copies", json!(2)),
    ] {
        item.as_object_mut().unwrap().entry(name).or_insert(value);
    }
    json!({ "version": 1, "event": "keep", "intent": "explicit",
        "kept_at": "2026-12-18T10:00:05Z", "key": key, "item": item })
    .to_string()
}

fn saved(outcome: Outcome) -> Vec<String> {
    match outcome {
        Outcome::Saved(ids) => ids,
        other => panic!("not saved: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn kept_text_and_links_are_saved_from_hepatis() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let cli = keeper(&service, folder.path()).await;

    let text = json!({ "kind": "text", "text": "Remember this", "source": null });
    let ids = saved(keep(&cli, &kept("hepatis-text-1", text)).await);
    let item = service.library.item(&ids[0]).await.unwrap();
    assert_eq!((item.kind, item.body.as_deref()), (Kind::Text, Some("Remember this")));
    assert_eq!((item.client.as_str(), item.intent), ("hepatis", Intent::Explicit));
    assert_eq!(item.application.as_deref(), Some("com.apple.Safari"));
    let at = time::OffsetDateTime::parse(
        &item.captured_at,
        &time::format_description::well_known::Rfc3339,
    );
    assert_eq!(at.unwrap().unix_timestamp(), 1_797_588_000);

    let link = json!({ "kind": "link", "text": "https://example.org/a", "source": {
        "client": "hepatis", "captured_at": "2026-12-18T10:00:00Z",
        "url": "https://example.org/where-it-was-copied", "observed_by": { "url": "pasteboard" } } });
    let ids = saved(keep(&cli, &kept("hepatis-link-1", link)).await);
    let item = service.library.item(&ids[0]).await.unwrap();
    assert_eq!((item.kind, item.url.as_deref()), (Kind::Link, Some("https://example.org/a")));
    assert_eq!(item.observed_by, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn kept_images_and_files_are_saved_with_their_bytes() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let cli = keeper(&service, folder.path()).await;

    let image = json!({ "kind": "image", "text": null,
        "image": { "uti": "public.png", "base64": BASE64.encode(MIXED) } });
    let ids = saved(keep(&cli, &kept("hepatis-image-1", image)).await);
    let item = service.library.item(&ids[0]).await.unwrap();
    assert_eq!((item.kind, item.media_type.as_deref()), (Kind::Image, Some("image/png")));
    let stored = folder.path().join("files").join(item.path.unwrap());
    assert_eq!(std::fs::read(stored).unwrap(), MIXED);

    let copied = folder.path().join("copied");
    std::fs::create_dir_all(copied.join("a folder")).unwrap();
    std::fs::write(copied.join("report.pdf"), REPORT).unwrap();
    std::fs::write(copied.join("notes.txt"), "plain words").unwrap();
    let one = json!({ "kind": "file", "files": [copied.join("report.pdf")] });
    let ids = saved(keep(&cli, &kept("hepatis-pdf-1", one)).await);
    assert_eq!(service.library.item(&ids[0]).await.unwrap().kind, Kind::Pdf);

    let many = json!({ "kind": "file",
        "files": [copied.join("report.pdf"), copied.join("a folder"), copied.join("notes.txt")] });
    let ids = saved(keep(&cli, &kept("hepatis-files-1", many.clone())).await);
    let kinds = [
        service.library.item(&ids[0]).await.unwrap().kind,
        service.library.item(&ids[1]).await.unwrap().kind,
    ];
    assert_eq!(kinds, [Kind::Pdf, Kind::File]);
    // Tried again, as after a retry: the same items.
    assert_eq!(saved(keep(&cli, &kept("hepatis-files-1", many)).await), ids);

    let folder_only = json!({ "kind": "file", "files": [copied.join("a folder")] });
    let outcome = keep(&cli, &kept("hepatis-folder-1", folder_only)).await;
    assert_eq!(outcome, Outcome::Failed("Cerebri keeps files, not folders".into()));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_source_a_copy_carried_comes_along() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let cli = keeper(&service, folder.path()).await;
    let token = service.token(&[Scope::ItemsRead]).await;

    let from_oculi = json!({ "kind": "image",
        "image": { "uti": "public.png", "base64": BASE64.encode(MIXED) },
        "source": { "client": "oculi", "captured_at": "2026-12-16T23:50:05+08:00",
            "intent": "automatic", "application": "Skim", "window_title": "attention.pdf",
            "document": "file:///Users/someone/Papers/attention.pdf", "page": 3,
            "observed_by": { "document": "app_script", "page": "app_script" }, "unknown": 1 } });
    let ids = saved(keep(&cli, &kept("hepatis-source-1", from_oculi)).await);
    let item = service.library.item(&ids[0]).await.unwrap();
    assert_eq!((item.client.as_str(), item.intent), ("hepatis", Intent::Explicit));
    // The recorder's own app, not the one Hepatis saw in front.
    assert_eq!(item.application.as_deref(), Some("Skim"));
    let read = body(service.get(&token, &format!("/items/{}", ids[0])).await).await;
    let source = &read["untrusted"]["source"];
    assert_eq!(source["document"], "file:///Users/someone/Papers/attention.pdf");
    assert_eq!(source["page"], 3);
    assert_eq!(source["observed_by"], json!({ "document": "app_script", "page": "app_script" }));
    let at = time::OffsetDateTime::parse(
        &item.captured_at,
        &time::format_description::well_known::Rfc3339,
    );
    assert_eq!(at.unwrap().unix_timestamp(), 1_797_436_205);

    // A source that would not pass is left out; the copy is still saved.
    let bad = json!({ "kind": "text", "text": "words", "source": { "client": "x",
        "captured_at": "2026-12-18T10:00:00Z", "url": "javascript:alert(1)" } });
    let ids = saved(keep(&cli, &kept("hepatis-source-2", bad)).await);
    let item = service.library.item(&ids[0]).await.unwrap();
    assert_eq!((item.url, item.application.as_deref()), (None, Some("com.apple.Safari")));
}

#[tokio::test(flavor = "multi_thread")]
async fn keeping_the_same_copy_again_saves_it_once() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let cli = keeper(&service, folder.path()).await;
    let text = json!({ "kind": "text", "text": "Twice" });

    let first = saved(keep(&cli, &kept("hepatis-same-1", text.clone())).await);
    assert_eq!(saved(keep(&cli, &kept("hepatis-same-1", text)).await), first);
    // Copied again later: the same key, another time. Already here.
    let later =
        json!({ "kind": "text", "text": "Twice", "last_copied_at": "2026-12-19T08:00:00Z" });
    assert_eq!(keep(&cli, &kept("hepatis-same-1", later)).await, Outcome::Saved(vec![]));
    assert_eq!(service.library.clients().await.unwrap(), ["hepatis"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_cannot_be_saved_now_is_tried_again_and_the_rest_fails() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let cli = keeper(&service, folder.path()).await;
    let text = json!({ "kind": "text", "text": "Later" });

    assert_eq!(
        keep(&cli, &json!({ "version": 1, "event": "discard" }).to_string()).await,
        Outcome::Ignored
    );
    // A later version may add fields; what is known is still read.
    let newer = kept("hepatis-newer-1", text.clone()).replace("\"version\":1", "\"version\":2");
    assert_eq!(saved(keep(&cli, &newer).await).len(), 1);

    let link = json!({ "kind": "link", "text": "not an address" });
    let refused = keep(&cli, &kept("hepatis-refused-1", link)).await;
    assert!(
        matches!(&refused, Outcome::Failed(why) if why.starts_with("Cerebri refused it:")),
        "{refused:?}"
    );
    assert!(matches!(keep(&cli, "{").await, Outcome::Failed(_)));

    // Nothing listens on a port that was free a moment ago.
    let free = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    let closed = client::Service::new(&folder.path().join("data"), port, OWN).unwrap();
    let offline = keep(&closed, &kept("hepatis-offline-1", text)).await;
    assert!(matches!(&offline, Outcome::Retry(why) if why.contains("not running")), "{offline:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_hook_runs_this_program_for_this_service() {
    let folder = TempDir::new().unwrap();
    let service = start(folder.path()).await;
    let script = crate::hepatis::hook_script(&service.app);
    let data = service.library.data();
    let port = service.base.rsplit(':').next().unwrap();
    let line =
        format!("exec '/usr/local/bin/cerebri' keep --data '{}' --port {port}", data.display());
    assert!(
        script.starts_with("#!/bin/sh\n") && script.ends_with(&format!("{line}\n")),
        "{script}"
    );

    let hooks = folder.path().join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    assert_eq!(crate::hepatis::installed(&hooks, &script), Some(false));
    crate::hepatis::write_hook(&hooks.join("cerebri"), &script).unwrap();
    assert_eq!(crate::hepatis::installed(&hooks, &script), Some(true));
    assert_eq!(crate::hepatis::installed(&hooks, "#!/bin/sh\nexec /elsewhere keep\n"), Some(false));
    assert_eq!(crate::hepatis::installed(&folder.path().join("none"), &script), None);
}
