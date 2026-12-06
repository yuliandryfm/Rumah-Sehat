import type { Metadata } from "next";
import { DetailTagihan } from "../../../../komponen/tagihan/DetailTagihan.tsx";
import { wajibSesi } from "../../../../lib/server/sesi.ts";
import { rujukanSah } from "../../../../lib/tagihan/model.ts";

export const metadata: Metadata = { title: "Detail invoice" };

/** UUID nil: pasti tidak ada, jadi API menjawab 404 dan halaman menampilkan "Data tidak ditemukan" (KR-14). */
const UUID_NIL = "00000000-0000-0000-0000-000000000000";

/** Segmen URL ter-decode; urutan `%` rusak = kosong (ditolak `rujukanSah`). */
function bacaRujukan(segmen: string): string {
  try {
    return decodeURIComponent(segmen);
  } catch {
    return "";
  }
}

/**
 * Detail invoice dan unduh (KR-28, CR-047 Paket 5b) dengan ID atau nomor invoice. Invoice perusahaan lain dijawab sama
 * dengan yang tidak ada (US-1909 AC4).
 */
export default async function HalamanDetailTagihan({ params }: { params: Promise<{ rujukan: string }> }) {
  const { csrfToken } = await wajibSesi();
  const { rujukan } = await params;
  const nilai = bacaRujukan(rujukan);
  // Bentuk selain UUID atau nomor invoice tidak pernah diteruskan ke API.
  return <DetailTagihan csrfToken={csrfToken} rujukan={rujukanSah(nilai) ? nilai : UUID_NIL} />;
}
