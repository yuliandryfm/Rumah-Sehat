import { DetailPendaftaranRekanan } from "../../../../komponen/pendaftaran-rekanan/DetailPendaftaranRekanan.tsx";
import { idAman } from "../../../../lib/mutasi/id.ts";
import { wajibSesi } from "../../../../lib/server/sesi.ts";

/** Detail pendaftaran satu rekanan (US-205 AC1/AC2; ubah data TD-656). Otorisasi di API Rust. */
export default async function HalamanDetailPendaftaranRekanan({
  params,
  searchParams,
}: {
  params: Promise<{ id: string }>;
  searchParams: Promise<{
    baru?: string | string[];
    diubah?: string | string[];
    periksa_ulang?: string | string[];
    verifikasi_ulang?: string | string[];
  }>;
}) {
  const { csrfToken } = await wajibSesi();
  const { id } = await params;
  const { baru, diubah, periksa_ulang, verifikasi_ulang } = await searchParams;
  return (
    <DetailPendaftaranRekanan
      csrfToken={csrfToken}
      partnerId={idAman(id)}
      baru={baru === "1"}
      diubah={diubah === "1"}
      periksaUlang={periksa_ulang === "1"}
      verifikasiUlang={verifikasi_ulang === "1"}
    />
  );
}
