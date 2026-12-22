//! Uploads: a file or a data URL going into `uploads/`, and coming back out for a prompt or to
//! a place the user picked.

use crate::support::{PIXEL, fresh, names_in};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use openchat_store::UploadKind;
use serde_json::json;
use std::fs;

#[test]
fn an_imported_file_is_copied_and_its_kind_goes_by_its_extension() {
    let (dir, store) = fresh();
    let src = dir.path().join("notes.md");
    fs::write(&src, "# hello").unwrap();
    let info = store.import_upload(&src).unwrap();
    assert_eq!(info.kind, UploadKind::Text);
    assert_eq!(info.mime, "text/markdown");
    assert_eq!(info.name, "notes.md");
    assert_eq!(info.size, 7);
    assert!(dir.path().join("uploads").join(&info.file).exists());
    // Reading a text upload returns its contents
    assert_eq!(serde_json::to_value(store.read_upload_data(&info.file).unwrap()).unwrap(), json!({ "kind": "text", "text": "# hello" }));
    // The fields the page is handed, and a message keeps in `extra.attachments`
    assert_eq!(
        serde_json::to_value(&info).unwrap(),
        json!({ "file": info.file, "name": "notes.md", "mime": "text/markdown", "kind": "text", "size": 7 })
    );
}

#[test]
fn an_image_saved_from_a_data_url_reads_back_as_the_same_data_url() {
    let (_dir, store) = fresh();
    let info = store.save_upload_data("generated", PIXEL).unwrap();
    assert_eq!(info.kind, UploadKind::Image);
    assert_eq!(info.mime, "image/png");
    assert!(info.file.ends_with(".png"));
    let back = store.read_upload_data(&info.file).unwrap();
    assert_eq!(back.kind, UploadKind::Image);
    assert_eq!(back.data_url.as_deref(), Some(PIXEL));
}

#[test]
fn data_that_is_no_data_url_is_refused() {
    let (_dir, store) = fresh();
    assert!(store.save_upload_data("x.png", "not-a-data-url").unwrap_err().message().contains("data URL"));
}

#[test]
fn an_extension_is_cleaned_so_that_the_stored_file_is_found_again() {
    let (_dir, store) = fresh();
    let saved = store.save_upload_data("note.txt ", "data:text/plain;base64,aGk=").unwrap();
    assert!(saved.file.ends_with(".txt"));
    let back = store.read_upload_data(&saved.file).unwrap();
    assert_eq!((back.kind, back.text.as_deref(), back.data_url), (UploadKind::Text, Some("hi"), None));
}

#[test]
fn only_formats_providers_read_count_as_images_and_a_pdf_reads_back_as_a_file_to_send() {
    let (_dir, store) = fresh();
    let read = |file: &str| serde_json::to_value(store.read_upload_data(file).unwrap()).unwrap();
    let svg = store.save_upload_data("drawing.svg", &format!("data:image/svg+xml;base64,{}", STANDARD.encode("<svg/>"))).unwrap();
    assert_eq!(svg.kind, UploadKind::Text); // sent as its markup, never as an image part
    assert_eq!(read(&svg.file), json!({ "kind": "text", "text": "<svg/>" }));
    let bmp = store.save_upload_data("scan.bmp", "data:image/bmp;base64,Qk0=").unwrap();
    assert_eq!(bmp.kind, UploadKind::File);
    assert_eq!(read(&bmp.file), json!({ "kind": "file" }));
    let pdf = store.save_upload_data("paper.pdf", "data:application/pdf;base64,JVBERi0=").unwrap();
    assert_eq!(pdf.kind, UploadKind::File);
    assert_eq!(read(&pdf.file), json!({ "kind": "pdf", "dataURL": "data:application/pdf;base64,JVBERi0=" }));
}

#[test]
fn an_oversized_file_is_refused_before_it_is_read() {
    let (dir, store) = fresh();
    let big = dir.path().join("huge.bin");
    fs::File::create(&big).unwrap().set_len(26 * 1024 * 1024).unwrap(); // sparse: no real 26 MB on disk
    assert!(store.import_upload(&big).unwrap_err().message().to_lowercase().contains("too large"));
    assert_eq!(names_in(&dir.path().join("uploads")), Vec::<String>::new());
}

#[test]
fn an_export_copies_the_file_to_the_place_chosen() {
    let (dir, store) = fresh();
    let info = store.save_upload_data("to-export.png", PIXEL).unwrap();
    let dest = dir.path().join("exported-copy.png");
    assert!(store.export_upload(&info.file, &dest).unwrap());
    assert!(dest.exists());
    assert_eq!(fs::read(&dest).unwrap()[..4], [0x89, 0x50, 0x4e, 0x47]);
}
