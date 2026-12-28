import type { Gagal } from "../../lib/pemulihan/klien.ts";

/** Halaman layar pemulihan; dipakai sebagai tujuan kembali bila jalur tidak bisa dibaca dari browser. */
const JALUR_BAWAAN = "/pemulihan-akses";

/** Tautan masuk lagi ke alur login BFF; `return_to` (didukung `/auth/login`, divalidasi `safeReturnPath`) hanya jalur, tanpa query. */
export function tautanMasukLagi(): string {
  const jalur = typeof window === "undefined" ? JALUR_BAWAAN : window.location.pathname;
  return `/auth/login?return_to=${encodeURIComponent(jalur)}`;
}

/**
 * Isi Alert galat panel pemulihan (TD-322): pesan dari kode, ditambah tautan "Masuk lagi" ke alur login BFF bila
 * sesi berakhir (401). Navigasi penuh (bukan `Link`): rute BFF. Tidak ada pengalihan otomatis (lihat `/sesi-berakhir`).
 */
export function PesanGalat({ galat }: { readonly galat: Pick<Gagal, "status" | "pesan"> }) {
  return (
    <>
      {galat.pesan}
      {galat.status === 401 ? (
        <div className="bo-aksi bo-aksi--peringatan">
          <a className="rs-btn rs-btn--primary" href={tautanMasukLagi()}>
            Masuk lagi
          </a>
        </div>
      ) : null}
    </>
  );
}
