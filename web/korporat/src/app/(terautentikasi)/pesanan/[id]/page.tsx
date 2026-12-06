import type { Metadata } from "next";
import { DetailPesanan } from "../../../../komponen/pesanan/DetailPesanan.tsx";
import { wajibSesi } from "../../../../lib/server/sesi.ts";

export const metadata: Metadata = { title: "Detail pesanan" };

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
/** UUID nil: pasti tidak ada, jadi API menjawab 404 dan halaman menampilkan "Data tidak ditemukan" (KR-14). */
const UUID_NIL = "00000000-0000-0000-0000-000000000000";

/** Detail pesanan (KR-26, CR-047 Paket 2). Pesanan perusahaan lain dijawab sama dengan yang tidak ada (US-1904 AC3). */
export default async function HalamanDetailPesanan({ params }: { params: Promise<{ id: string }> }) {
  const { csrfToken } = await wajibSesi();
  const { id } = await params;
  // ID yang bukan UUID tidak pernah diteruskan ke API.
  return <DetailPesanan csrfToken={csrfToken} id={UUID.test(id) ? id : UUID_NIL} />;
}
