import type { Metadata } from "next";
import { PesananDibuat } from "../../../../../komponen/pesanan/PesananDibuat.tsx";
import { wajibSesi } from "../../../../../lib/server/sesi.ts";

export const metadata: Metadata = { title: "Pesanan dibuat" };

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
/** UUID nil: pasti tidak ada, jadi API menjawab 404 dan halaman menampilkan "Data tidak ditemukan" (KR-14). */
const UUID_NIL = "00000000-0000-0000-0000-000000000000";

/** Layar KR-24 setelah konfirmasi pesanan sukses (CR-047 Paket 5b, TD-382). */
export default async function HalamanPesananDibuat({ params }: { params: Promise<{ id: string }> }) {
  const { csrfToken } = await wajibSesi();
  const { id } = await params;
  return <PesananDibuat csrfToken={csrfToken} id={UUID.test(id) ? id : UUID_NIL} />;
}
