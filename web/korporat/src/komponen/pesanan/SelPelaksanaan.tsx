import { pelaksanaan } from "../../lib/pesanan/model.ts";

export interface SelPelaksanaanProps {
  readonly status: string;
  readonly mulai?: string | null | undefined;
  readonly zona?: string | null | undefined;
}

/**
 * Sel kolom "Pelaksanaan" daftar pesanan (TD-351, mockup Beranda arah B): tanggal di baris pertama dan jam berzona lokasi
 * di baris kedua (AB-40), atau keadaan redup ("Menunggu jadwal", "Tidak dilaksanakan") bila belum/tidak ada jadwal.
 */
export function SelPelaksanaan({ status, mulai, zona }: SelPelaksanaanProps) {
  const p = pelaksanaan(status, mulai, zona);
  if (p.jenis === "teks") return <span className="kp-pelaksanaan kp-pelaksanaan--redup">{p.teks}</span>;
  return (
    <span className="kp-pelaksanaan">
      <span className="kp-pelaksanaan__tanggal">{p.jadwal.tanggalPenuh}</span>
      <span className="kp-pelaksanaan__jam">{p.jadwal.jam}</span>
    </span>
  );
}
