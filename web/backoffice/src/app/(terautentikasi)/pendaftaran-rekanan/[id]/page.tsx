import { DetailPendaftaranRekanan } from "../../../../komponen/pendaftaran-rekanan/DetailPendaftaranRekanan.tsx";
import { idAman } from "../../../../lib/mutasi/id.ts";
import { wajibSesi } from "../../../../lib/server/sesi.ts";

/** Detail pendaftaran satu rekanan (US-205 AC1/AC2). Otorisasi di API Rust. */
export default async function HalamanDetailPendaftaranRekanan({
  params,
  searchParams,
}: {
  params: Promise<{ id: string }>;
  searchParams: Promise<{ baru?: string | string[] }>;
}) {
  const { csrfToken } = await wajibSesi();
  const { id } = await params;
  const { baru } = await searchParams;
  return <DetailPendaftaranRekanan csrfToken={csrfToken} partnerId={idAman(id)} baru={baru === "1"} />;
}
