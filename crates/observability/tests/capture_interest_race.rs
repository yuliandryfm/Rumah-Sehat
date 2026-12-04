//! Regresi TD-230 (KEPUTUSAN-890): kejadian log tidak boleh hilang dari subscriber test yang dipasang dengan
//! `tracing::subscriber::set_default` hanya karena callsite yang sama pertama kali dilewati di thread lain
//! yang tidak memasang subscriber (test lain yang berjalan paralel di biner yang sama).
//!
//! Penyebab (tracing-core 0.1.36, `src/callsite.rs`): selama hanya satu dispatcher terdaftar
//! (`has_just_one`), registrasi callsite menghitung `Interest` dari `dispatcher::get_default` milik thread
//! yang meregistrasi. Thread tanpa subscriber menghasilkan `Interest::never` yang disimpan global, sehingga
//! kejadian dari callsite itu dibuang juga di thread yang sedang menangkap log, sampai ada dispatcher baru.
//! Dengan `tracing::subscriber::set_default(subscriber(layer))` langsung, test ini MERAH (0 dari 2 kejadian);
//! dengan [`set_default_for_test`] HIJAU.
//! Berkas ini sengaja berisi satu test saja supaya dispatcher test di thread ini satu-satunya yang terdaftar.

#![allow(clippy::unwrap_used, clippy::expect_used)] // berkas test

use foundation::FixedClock;
use observability::LogLevel;
use observability::log::{Component, JsonLogLayer, LogSink, MemorySink, set_default_for_test};
use std::sync::Arc;
use std::sync::mpsc;
use time::OffsetDateTime;

/// Satu callsite yang dilewati dari dua thread.
fn emit() {
    tracing::warn!(marker = "kejadian_bersama", "callsite_bersama");
}

#[test]
fn event_first_seen_on_a_thread_without_subscriber_is_still_captured() {
    let sink = MemorySink::default();
    let layer = JsonLogLayer::new(
        Component::Api,
        LogLevel::Info,
        Arc::new(FixedClock::new(OffsetDateTime::UNIX_EPOCH)),
    )
    .with_sinks(
        Arc::new(sink.clone()) as Arc<dyn LogSink>,
        Arc::new(MemorySink::default()) as Arc<dyn LogSink>,
    );
    let _guard = set_default_for_test(layer);

    // Thread lain tanpa subscriber melewati callsite lebih dulu (urutan dipaksa, bukan kebetulan).
    let (done_tx, done_rx) = mpsc::channel();
    let other = std::thread::spawn(move || {
        emit();
        done_tx.send(()).unwrap();
    });
    done_rx.recv().unwrap();
    other.join().unwrap();

    emit();
    emit();
    let text = sink.text();
    assert_eq!(text.matches("kejadian_bersama").count(), 2, "{text}");
}
