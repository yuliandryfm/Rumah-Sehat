"use client";

import { Alert, Button } from "@rs/ui";
import { useEffect, useMemo, useRef, useState } from "react";
import { PESAN_TIDAK_BERLAKU, bacaTokenFragmen, buatKlienBantuan, type KlienBantuan } from "../../lib/bantuan-akses/klien.ts";

export interface BatalPemulihanProps {
  /** Hanya untuk test. */
  readonly klien?: KlienBantuan;
}

type Keadaan = "memeriksa" | "siap" | "tidak-berlaku" | "dibatalkan";

/**
 * Halaman "Bukan saya, batalkan" dari email pemberitahuan pemulihan akses (A32-T15 bagian P4; ADR-032 butir 7.3
 * Masa tunggu langkah 1; rancangan §3.2; KEPUTUSAN-1006). Token dibaca SEKALI dari fragmen `#t=<43 karakter>`
 * (fragmen tidak dikirim ke server dan dibuang dari Referer), lalu fragmen dan query langsung dibuang dari bilah
 * alamat dengan `history.replaceState` SEBELUM tombol dirender (review keamanan S-05). Token hanya disimpan di
 * memori komponen (ref): tidak di DOM, URL, log, `localStorage`, atau `sessionStorage`. POST hanya sesudah klik
 * eksplisit (pemindai tautan email tidak membatalkan apa pun). Format salah = pesan "tidak berlaku" tanpa API.
 */
export function BatalPemulihan({ klien }: BatalPemulihanProps) {
  const api = useMemo(() => klien ?? buatKlienBantuan(), [klien]);
  const [keadaan, setKeadaan] = useState<Keadaan>("memeriksa");
  const [galat, setGalat] = useState<string | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const token = useRef<string | null>(null);
  // StrictMode menjalankan efek dua kali di development; fragmen hanya dibaca sekali (sesudah dibuang, kosong).
  const dibaca = useRef(false);

  useEffect(() => {
    if (dibaca.current) return;
    dibaca.current = true;
    const hash = window.location.hash;
    // (1) Bilah alamat dibersihkan SEGERA: pertahankan state router; buang query dan fragmen (S-05).
    window.history.replaceState(window.history.state, "", window.location.pathname);
    token.current = bacaTokenFragmen(hash);
    // (2) Review keamanan R-01 (KEPUTUSAN-1005): App Router Next.js 16.4.6 menyimpan URL awal berfragmen sebagai
    // `canonicalUrl` (create-initial-router-state.js), dan panggilan (1) tidak menyinkronkannya karena state berisi
    // `__NA` (app-router.js melewati sinkronisasi) dan efek anak berjalan sebelum patch `history` AppRouter
    // terpasang. Tanpa langkah ini, perubahan state router berikutnya (Link, refresh, server action, HMR) menulis
    // ulang URL beserta `#t=<token>`. Sesudah giliran efek selesai (patch sudah terpasang), `replaceState` tanpa
    // `__NA` dipanggil sekali lagi: patch Next.js menyalin state internalnya dan memperbarui URL router ke path tanpa
    // fragmen. Tombol baru dirender SESUDAH sinkronisasi ini, jadi tidak pernah tampil selama token ada di URL atau
    // di state router. PENJAGA: halaman ini tidak memakai `next/link`, `useRouter`/`next/navigation`, atau server
    // action (test statis `batal.test.ts`) sampai sinkronisasi dibuktikan e2e (TD-276).
    setTimeout(() => {
      const state: unknown = window.history.state;
      const sisa: Record<string, unknown> = typeof state === "object" && state !== null ? { ...(state as Record<string, unknown>) } : {};
      Reflect.deleteProperty(sisa, "__NA");
      window.history.replaceState(sisa, "", window.location.pathname);
      setKeadaan(token.current === null ? "tidak-berlaku" : "siap");
    }, 0);
  }, []);

  const batalkan = async () => {
    const t = token.current;
    if (t === null || sibuk) return;
    setGalat(null);
    setSibuk(true);
    const h = await api.batalkan(t);
    setSibuk(false);
    if (h.ok) {
      token.current = null;
      setKeadaan("dibatalkan");
      return;
    }
    if (h.status === 404) {
      token.current = null;
      setKeadaan("tidak-berlaku");
      return;
    }
    // 429, 503, jaringan, dan galat lain: token tetap di memori sehingga dapat ditekan lagi.
    setGalat(h.pesan);
  };

  if (keadaan === "dibatalkan") {
    return (
      <section aria-labelledby="judul-batal" className="kp-daftar">
        <h1 id="judul-batal" tabIndex={-1} ref={(el) => el?.focus()}>
          Permintaan pemulihan akses dibatalkan
        </h1>
        <div role="status">
          <p>
            Bila bukan Anda, segera atur ulang password lewat &quot;Lupa kata sandi?&quot; di halaman masuk Member
            Area HR Ruang Sehat dan hubungi Layanan Pelanggan Ruang Sehat.
          </p>
        </div>
        <p>
          <a href="/bantuan-akses">Ajukan permintaan baru</a>
        </p>
      </section>
    );
  }

  return (
    <section aria-labelledby="judul-batal" className="kp-daftar">
      <h1 id="judul-batal">Batalkan permintaan pemulihan akses</h1>
      {keadaan === "tidak-berlaku" ? (
        <Alert variant="warning" title="Tautan tidak berlaku">
          {PESAN_TIDAK_BERLAKU}
        </Alert>
      ) : (
        <p>
          Anda membuka tautan dari email pemberitahuan pemulihan akses. Bila Anda tidak mengajukan permintaan ini,
          batalkan sekarang.
        </p>
      )}
      {galat === null ? null : (
        <Alert variant="danger" title="Pembatalan belum terkirim">
          {galat}
        </Alert>
      )}
      {keadaan === "siap" ? (
        <div className="kp-baris-aksi kp-kiri">
          <Button variant="destructive" loading={sibuk} loadingLabel="Membatalkan..." onClick={() => void batalkan()}>
            Bukan saya, batalkan
          </Button>
        </div>
      ) : null}
    </section>
  );
}
