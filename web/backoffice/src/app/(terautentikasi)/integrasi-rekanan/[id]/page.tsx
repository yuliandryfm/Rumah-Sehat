import { DetailIntegrasiRekanan } from "../../../../komponen/integrasi-rekanan/DetailIntegrasiRekanan.tsx";
import { idAman } from "../../../../lib/mutasi/id.ts";
import { wajibSesi } from "../../../../lib/server/sesi.ts";

/** Detail dan ubah status integrasi satu rekanan (US-1405 AC1). Otorisasi di API Rust. */
export default async function HalamanDetailIntegrasiRekanan({ params }: { params: Promise<{ id: string }> }) {
  const { csrfToken } = await wajibSesi();
  const { id } = await params;
  return <DetailIntegrasiRekanan csrfToken={csrfToken} partnerId={idAman(id)} />;
}
