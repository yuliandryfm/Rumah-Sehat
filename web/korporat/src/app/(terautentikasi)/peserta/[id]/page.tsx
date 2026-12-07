import type { Metadata } from "next";
import { DetailPeserta } from "../../../../komponen/peserta/DetailPeserta.tsx";
import { wajibSesi } from "../../../../lib/server/sesi.ts";

export const metadata: Metadata = { title: "Detail peserta" };

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
/** UUID nil: pasti tidak ada, jadi API menjawab 404 dan halaman menampilkan "Data tidak ditemukan" (KR-14). */
const UUID_NIL = "00000000-0000-0000-0000-000000000000";

/**
 * Detail, ubah, dan hapus peserta (CR-051 P2, US-1918 AC7-AC11). Peserta perusahaan lain dijawab sama dengan yang tidak
 * ada (AC11, KU-03). Data peserta dimuat di klien lewat BFF (`no-store`), tidak dirender di server.
 */
export default async function HalamanDetailPeserta({ params }: { params: Promise<{ id: string }> }) {
  const { csrfToken } = await wajibSesi();
  const { id } = await params;
  // ID yang bukan UUID tidak pernah diteruskan ke API.
  return <DetailPeserta csrfToken={csrfToken} id={UUID.test(id) ? id : UUID_NIL} />;
}
