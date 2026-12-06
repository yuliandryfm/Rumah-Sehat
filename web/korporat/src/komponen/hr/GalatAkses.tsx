"use client";

import { Alert, Button } from "@rs/ui";
import Link from "next/link";
import { useEffect } from "react";
import { KODE_AKTIVASI_DIPROSES, KODE_AKUN_NONAKTIF, KODE_CSRF_DITOLAK, type Gagal } from "../../lib/hr/klien.ts";
import { hapusNiat, penyimpananSesi } from "../../lib/pemulihan/niat.ts";

/** Kontak Layanan Pelanggan belum ditetapkan `[TIDAK DIKETAHUI]` (brief web korporat §3); tidak dikarang. */
const KONTAK_BELUM_ADA = "Hubungi Layanan Pelanggan Ruang Sehat.";

/**
 * Layar akun nonaktif untuk pemegang sesi yang sah (KU-10, US-1904 AC5): hanya muncul dari 401 `2004`.
 * Jalur masuk memakai pesan seragam (`/akun-nonaktif` publik, UP-73), jadi status akun tidak bocor ke orang
 * yang belum berhasil masuk. Dirender di dalam `<main>` kerangka, bukan `<main>` sendiri.
 */
export function LayarAkunNonaktif() {
  return (
    <section aria-labelledby="judul-akun-nonaktif" className="kp-bagian">
      <h1 id="judul-akun-nonaktif">Akun nonaktif</h1>
      <Alert variant="danger" title="Akun atau perusahaan Anda dinonaktifkan">
        Anda tidak dapat memakai member area lagi dengan akun ini. {KONTAK_BELUM_ADA}
      </Alert>
    </section>
  );
}

/**
 * Akses ditolak: perusahaan belum Aktif (menunggu verifikasi atau ditolak) → API menjawab 403 (US-1901 AC6).
 * Layar ini tidak menebak status; status, alasan penolakan, dan dokumen ada di halaman Status verifikasi
 * (F1-T103, `GET /v1/corporate/documents`), yang ditautkan dari sini.
 */
export function LayarPerusahaanBelumAktif() {
  return (
    <section aria-labelledby="judul-belum-aktif" className="kp-bagian">
      <h1 id="judul-belum-aktif">Menu ini belum dapat dipakai</h1>
      <Alert variant="warning" title="Perusahaan Anda belum aktif">
        Menu ini terbuka setelah perusahaan Anda diverifikasi dan berstatus Aktif. Bila Anda perlu bantuan, {KONTAK_BELUM_ADA.toLowerCase()}
      </Alert>
      <p>
        <Link href="/verifikasi" prefetch={false}>Lihat status verifikasi dan dokumen perusahaan</Link>
      </p>
    </section>
  );
}

/**
 * Aktivasi akun HR belum tercatat (401 `2007`, KEPUTUSAN-855, TD-211). Biasanya login pertama baru terbaca backend
 * sesaat kemudian (TD-196), tetapi akun yang tertolak masa berlaku tautan (KEPUTUSAN-832) tidak pulih sendiri dan harus
 * dihapus lalu diundang ulang (TD-198), jadi teksnya netral tanpa janji waktu (KEPUTUSAN-859). BFF mempertahankan
 * sesi, jadi "Coba lagi" cukup memuat ulang halaman. Tidak ada pengalihan otomatis ke login: pengalihan itu memicu
 * login SSO tanpa interaksi dan putaran 401 berikutnya.
 */
export function LayarAktivasiDiproses({ muatUlang = muatUlangBawaan }: { muatUlang?: () => void }) {
  return (
    <section aria-labelledby="judul-aktivasi-diproses" className="kp-bagian">
      <h1 id="judul-aktivasi-diproses">Aktivasi akun belum selesai</h1>
      <Alert variant="info" title="Akun Anda belum dapat dipakai">
        Aktivasi akun Anda belum selesai. Coba lagi nanti; bila tetap muncul, hubungi admin perusahaan Anda.
      </Alert>
      <p>
        <Button variant="secondary" onClick={muatUlang}>
          Coba lagi
        </Button>
      </p>
    </section>
  );
}

const muatUlangBawaan = (): void => {
  window.location.reload();
};

function Sesi401({ arahkan }: { arahkan: (url: string) => void }) {
  // BFF sudah menghapus sesi dan cookie saat API menjawab 401: tidak ada yang tersisa selain masuk lagi.
  useEffect(() => {
    arahkan("/auth/login");
  }, [arahkan]);
  return (
    <section aria-labelledby="judul-sesi" className="kp-bagian">
      <h1 id="judul-sesi">Sesi berakhir</h1>
      <Alert variant="info" title="Masuk lagi untuk melanjutkan">
        Anda dialihkan ke halaman masuk. <a href="/auth/login">Masuk lagi</a>
      </Alert>
    </section>
  );
}

/**
 * Setiap 401 yang sampai ke layar ini (bukan `2008`, yang tidak pernah dipetakan ke sini) menghapus niat jawaban rekan
 * pemulihan yang tertunda (review keamanan P7 N-1, KEPUTUSAN-1083).
 */
function HapusNiat() {
  useEffect(() => {
    hapusNiat(penyimpananSesi());
  }, []);
  return null;
}

const arahkanBawaan = (url: string): void => {
  window.location.assign(url);
};

/**
 * Memetakan galat akses ke layar: 401 `2004` → akun nonaktif, 401 `2007` → aktivasi sedang diproses (tanpa
 * pengalihan), 401 lain → alihkan ke login, 403 → perusahaan
 * belum aktif, kecuali 403 `2005` (penolakan CSRF/Origin oleh BFF) yang ditampilkan pemanggil sebagai pesan biasa. Galat lain: `null` (pemanggil menampilkan pesan sendiri). Bukan kontrol akses (ADR-012).
 */
export function GalatAkses({
  galat,
  arahkan = arahkanBawaan,
  muatUlang,
}: {
  galat: Gagal | null;
  arahkan?: (url: string) => void;
  muatUlang?: () => void;
}) {
  if (galat === null) return null;
  if (galat.status === 401) {
    return (
      <>
        <HapusNiat />
        {galat.kode === KODE_AKUN_NONAKTIF ? (
          <LayarAkunNonaktif />
        ) : galat.kode === KODE_AKTIVASI_DIPROSES ? (
          <LayarAktivasiDiproses {...(muatUlang === undefined ? {} : { muatUlang })} />
        ) : (
          <Sesi401 arahkan={arahkan} />
        )}
      </>
    );
  }
  if (galat.status === 403 && galat.kode !== KODE_CSRF_DITOLAK) return <LayarPerusahaanBelumAktif />;
  return null;
}

export const adalahGalatAkses = (g: Gagal | null): boolean =>
  g !== null && (g.status === 401 || (g.status === 403 && g.kode !== KODE_CSRF_DITOLAK));
