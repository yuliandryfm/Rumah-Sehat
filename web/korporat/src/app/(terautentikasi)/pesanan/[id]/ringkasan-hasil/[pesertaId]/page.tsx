import type { Metadata } from "next";
import { DetailRingkasanHasilPeserta } from "../../../../../../komponen/pesanan/DetailRingkasanHasilPeserta.tsx";
import { wajibSesi } from "../../../../../../lib/server/sesi.ts";

export const metadata: Metadata = { title: "Ringkasan hasil peserta" };

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
/** UUID nil: pasti tidak ada, jadi API menjawab 404 dan halaman menampilkan "Data tidak ditemukan" (KR-14). */
const UUID_NIL = "00000000-0000-0000-0000-000000000000";

/** Detail ringkasan satu peserta (US-1914 AC2). Peserta atau pesanan perusahaan lain dijawab sama dengan yang tidak ada. */
export default async function HalamanDetailRingkasanHasilPeserta({ params }: { params: Promise<{ id: string; pesertaId: string }> }) {
  const { csrfToken } = await wajibSesi();
  const { id, pesertaId } = await params;
  return (
    <DetailRingkasanHasilPeserta
      csrfToken={csrfToken}
      id={UUID.test(id) ? id : UUID_NIL}
      pesertaId={UUID.test(pesertaId) ? pesertaId : UUID_NIL}
    />
  );
}
