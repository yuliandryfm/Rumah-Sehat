import type { RekeningInvoice } from "../../lib/tagihan/klien.ts";
import { PENANDA_REKENING, TAMPILKAN_REKENING_LENGKAP } from "../../lib/tagihan/model.ts";

export interface RekeningTujuanProps {
  /** Salinan rekening tujuan saat invoice terbit (bukan konfigurasi terkini). */
  readonly rekening: RekeningInvoice;
  /** Hanya untuk test; bawaan {@link TAMPILKAN_REKENING_LENGKAP}. */
  readonly lengkap?: boolean;
}

/**
 * Rekening tujuan invoice (US-1909 AC1). Satu-satunya tempat rekening tampil di web korporat, supaya peralihan ke
 * penanda saja (brief KR-28) cukup satu baris di `TAMPILKAN_REKENING_LENGKAP` (KEPUTUSAN-1392, KEPUTUSAN-1375). Nomor invoice sebagai berita transfer dan tombol salin adalah KR-29 (US-1910), belum di sini.
 */
export function RekeningTujuan({ rekening, lengkap = TAMPILKAN_REKENING_LENGKAP }: RekeningTujuanProps) {
  return (
    <section aria-labelledby="judul-rekening-tujuan" className="kp-panel">
      <h2 id="judul-rekening-tujuan">Rekening tujuan</h2>
      {lengkap ? (
        <dl className="kp-profil">
          <dt>Bank</dt>
          <dd>{rekening.bank_name}</dd>
          <dt>Atas nama</dt>
          <dd>{rekening.account_holder}</dd>
          <dt>Nomor rekening</dt>
          <dd>{rekening.account_number}</dd>
        </dl>
      ) : (
        <p>{PENANDA_REKENING}</p>
      )}
    </section>
  );
}
