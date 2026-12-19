import { FormUbahRekanan } from "../../../../../komponen/pendaftaran-rekanan/FormUbahRekanan.tsx";
import { idAman } from "../../../../../lib/mutasi/id.ts";
import { wajibSesi } from "../../../../../lib/server/sesi.ts";

/** Ubah data pendaftaran rekanan yang masih Menunggu verifikasi (TD-656). Otorisasi di API Rust. */
export default async function HalamanUbahRekanan({ params }: { params: Promise<{ id: string }> }) {
  const { csrfToken } = await wajibSesi();
  const { id } = await params;
  return <FormUbahRekanan csrfToken={csrfToken} partnerId={idAman(id)} />;
}
