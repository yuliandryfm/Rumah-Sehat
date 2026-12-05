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
    // Pertahankan state router; buang query dan fragmen (S-05).
    window.history.replaceState(window.history.state, "", window.location.pathname);
    token.current = bacaTokenFragmen(hash);
    setKeadaan(token.current === null ? "tidak-berlaku" : "siap");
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
