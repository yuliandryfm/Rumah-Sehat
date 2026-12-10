import { DetailKeuanganRekanan } from "../../../../komponen/keuangan-rekanan/DetailKeuanganRekanan.tsx";
import { idAman } from "../../../../lib/mutasi/id.ts";
import { wajibSesi } from "../../../../lib/server/sesi.ts";

/** Keuangan satu rekanan (CR-057 Paket 1, US-1923, US-1926 AC1). Otorisasi di API Rust. */
export default async function HalamanDetailKeuanganRekanan({ params }: { params: Promise<{ id: string }> }) {
  const { csrfToken } = await wajibSesi();
  const { id } = await params;
  return <DetailKeuanganRekanan csrfToken={csrfToken} partnerId={idAman(id)} />;
}
