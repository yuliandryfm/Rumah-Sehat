import { DetailPesananKorporat } from "../../../../komponen/pesanan-korporat/DetailPesananKorporat.tsx";
import { idAman } from "../../../../lib/mutasi/id.ts";
import { wajibSesi } from "../../../../lib/server/sesi.ts";

/** Detail pesanan korporat dan penetapan jadwal (US-1911 AC1, AC2; TD-740(f)). Otorisasi di API Rust. */
export default async function HalamanDetailPesananKorporat({ params }: { params: Promise<{ id: string }> }) {
  const { csrfToken } = await wajibSesi();
  const { id } = await params;
  return <DetailPesananKorporat csrfToken={csrfToken} pesananId={idAman(id)} />;
}
