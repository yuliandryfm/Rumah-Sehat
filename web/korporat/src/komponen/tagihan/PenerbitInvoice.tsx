import type { PenerbitInvoice as DataPenerbit } from "../../lib/tagihan/klien.ts";
import { TEKS_PERAN_RUANG_SEHAT } from "../../lib/tagihan/model.ts";

export interface PenerbitInvoiceProps {
  /** Salinan identitas klinik saat invoice terbit (bukan data rekanan terkini). */
  readonly penerbit: DataPenerbit;
}

/**
 * Identitas penerbit invoice (US-1909 AC1, CR-057 Paket 4A, ADR-036 butir 3): invoice diterbitkan atas nama klinik
 * pelaksana, Ruang Sehat sebagai platform dan penagih. NPWP hanya tampil bila klinik punya NPWP; status PKP tidak pernah
 * tampil (review B-1 CR-057). Invoice tidak memuat rekening tujuan (US-1909 AC7).
 */
export function PenerbitInvoice({ penerbit }: PenerbitInvoiceProps) {
  return (
    <section aria-labelledby="judul-penerbit-invoice" className="kp-panel">
      <h2 id="judul-penerbit-invoice">Diterbitkan oleh</h2>
      <dl className="kp-profil">
        <dt>Klinik</dt>
        <dd>{penerbit.legal_name}</dd>
        <dt>Alamat</dt>
        <dd>{penerbit.address}</dd>
        {penerbit.npwp === null || penerbit.npwp === undefined ? null : (
          <>
            <dt>NPWP</dt>
            <dd>{penerbit.npwp}</dd>
          </>
        )}
      </dl>
      <p className="kp-catatan">{TEKS_PERAN_RUANG_SEHAT}</p>
    </section>
  );
}
